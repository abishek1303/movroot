use super::{Error, Result, Store, attempts::settle_attempt, now, runs::Usage};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

const INCLUDED_SUGGESTION: &str = "i.disposition='place' AND i.decision='pending'
    AND (i.explicit_operation=1 OR (CASE WHEN i.destination_edited=1 THEN i.edited_folder_id ELSE i.target_folder_id END) IS NOT NULL)";

pub struct Member {
    pub alias: String,
    pub file: String,
    pub version: String,
    pub name: String,
    pub digest: Option<[u8; 32]>,
    pub projection: Option<[u8; 32]>,
    pub result: Option<Uuid>,
    pub hold: Option<&'static str>,
    pub inherited: bool,
}

impl Store {
    pub async fn organization_file(
        &self,
        workspace: String,
        object: Vec<u8>,
        stamp: Vec<u8>,
    ) -> Result<Option<(String, String)>> {
        self.read(move |db| Ok(db.query_row(
            "SELECT f.id,v.id FROM files f JOIN file_versions v ON v.file_id=f.id
             WHERE f.workspace_id=?1 AND f.object_key=?2 AND v.stat_stamp=?3 AND f.removed_at IS NULL AND v.superseded_at IS NULL",
            params![workspace,object,stamp], |r| Ok((r.get(0)?,r.get(1)?))).optional()?)).await
    }

    pub async fn begin_organization(
        &self,
        id: Uuid,
        workspace: String,
        scan: i64,
        members: Vec<Member>,
        manifest: Value,
        budget: i64,
        parent: Option<Uuid>,
        base: Option<Uuid>,
    ) -> Result<()> {
        let process = self.process.to_string();
        self.write(move |db| {
            let id = id.to_string();
            db.execute("INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,parent_run_id,base_plan_id)
                VALUES (?1,?2,?3,?4,'running',?5,?6,?7,?8,?9)", params![id,workspace,scan,process,budget,manifest.to_string(),now(),parent.map(|id|id.to_string()),base.map(|id|id.to_string())])?;
            for (ordinal,m) in members.into_iter().enumerate() {
                let result = m.result.map(|id| id.to_string());
                let inserted = db.execute("INSERT INTO organization_members(run_id,ordinal,alias,file_id,file_version_id,display_name,source_sha256,projection_sha256,analysis_result_id,result_id_at_capture,analysis_profile_id,representation,disposition,hold_reason,location_json)
                    SELECT ?1,?2,?3,v.file_id,v.id,?6,?7,?12,a.id,a.id,a.profile_id,a.representation,CASE WHEN ?11 THEN 'inherited' WHEN a.id IS NULL THEN 'held' ELSE 'eligible' END,?9,(SELECT location_json FROM discovery_run_files WHERE scan_id=?13 AND file_version_id=v.id)
                    FROM file_versions v JOIN files f ON f.id=v.file_id LEFT JOIN analysis_results a ON a.id=?8 AND a.id IN (SELECT analysis_result_id FROM published_file_result_refs WHERE file_version_id=v.id)
                    WHERE f.id=?4 AND v.id=?5 AND f.workspace_id=?10 AND f.removed_at IS NULL AND v.superseded_at IS NULL
                      AND (?8 IS NULL OR (v.source_sha256=?7 AND a.id IS NOT NULL))",
                    params![id,ordinal as i64,m.alias,m.file,m.version,m.name,m.digest.as_ref().map(|d| d.as_slice()),result,m.hold,workspace,m.inherited,m.projection.as_ref().map(|d|d.as_slice()),scan])?;
                if inserted != 1 { return Err(Error::Unavailable); }
            }
            Ok(())
        }).await
    }

    pub async fn reserve_organization(
        &self,
        run: Uuid,
        stage: crate::organization::model::Stage,
        ordinal: i64,
        reserve: i64,
        hash: [u8; 32],
        corrective: Option<&'static str>,
    ) -> Result<super::runs::Reservation> {
        let kind = stage.key();
        let pricing = crate::inference::file::PRICING.checked_on.clone();
        let write_failed = self.write_failed.clone();
        self.write(move |db| {
            if write_failed.load(std::sync::atomic::Ordering::Acquire){return Err(Error::Unavailable);}
            let run = run.to_string();
            let limit: i64 = db.query_row("SELECT spending_limit FROM release_preferences", [], |row| row.get(0))?;
            let (shared, budget): (i64, i64) = db.query_row(
                "SELECT coalesce((SELECT sum(amount) FROM admission_estimates WHERE ?4 OR process_id=r.process_id),0)
                    +(SELECT amount FROM admission_outstanding), r.budget_nanos
                 FROM organization_runs r WHERE r.id=?1 AND r.state='running' AND ?3>=0
                 AND ?3 < coalesce(json_extract(r.manifest_json,'$.stages.'||?2),0)",
                 params![run,kind,ordinal,limit>0], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let (spent, pending): (i64, i64) = db.query_row(
                "WITH RECURSIVE chain(id) AS (
                     SELECT ?1 UNION
                     SELECT r.parent_run_id FROM organization_runs r JOIN chain c ON r.id=c.id
                     WHERE r.parent_run_id IS NOT NULL
                 )
                 SELECT coalesce(sum(CASE a.accounting_state
                     WHEN 'outstanding' THEN a.reserve_nanos WHEN 'reconciled' THEN a.estimated_nanos END),0),
                     coalesce(sum(CASE WHEN s.run_id=?1 AND s.state='claimed'
                          AND a.accounting_state='outstanding'
                          AND a.transport_state IN ('reserved','possibleSend') THEN a.reserve_nanos END),0)
                 FROM chain c JOIN organization_steps s ON s.run_id=c.id
                 JOIN inference_attempts a ON a.organization_step_id=s.id",
                 [&run], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let fits = |released: i64| {
                shared.saturating_sub(released).checked_add(reserve)
                    .is_some_and(|v| limit == 0 || v <= limit)
                    && spent.saturating_sub(released).checked_add(reserve)
                        .is_some_and(|v| v <= budget)
            };
            if !fits(0) {
                return Ok(if pending > 0 && fits(pending) {
                    super::runs::Reservation::WaitForSettlement
                } else {
                    super::runs::Reservation::BudgetExceeded
                });
            }
            let (step, attempt_no) = if let Some(failure) = corrective {
                // Keep the original input digest for reuse of the validated logical step.
                let step = db.query_row(
                    "UPDATE organization_steps SET state='claimed',failure_code=NULL
                     WHERE run_id=?1 AND kind=?2 AND kind='direct' AND ordinal=?3
                       AND state='failed' AND failure_code=?4
                       AND failure_code IN ('proposalFolderEvidence','proposalFolderDescription','outputExhausted')
                       AND EXISTS (SELECT 1 FROM inference_attempts a
                           WHERE a.organization_step_id=organization_steps.id AND a.attempt_no=1
                             AND a.transport_state='failed' AND a.accounting_state='reconciled'
                             AND a.failure_code=?4)
                       AND NOT EXISTS (SELECT 1 FROM inference_attempts a
                           WHERE a.organization_step_id=organization_steps.id AND a.attempt_no>1)
                     RETURNING id",
                    params![run,kind,ordinal,failure], |row| row.get::<_, String>(0),
                ).optional()?;
                let Some(step) = step else { return Ok(super::runs::Reservation::Unavailable); };
                (step, 2)
            } else {
                let step = Uuid::new_v4().to_string();
                db.execute("INSERT INTO organization_steps(id,run_id,kind,ordinal,state,input_digest) VALUES (?1,?2,?3,?4,'claimed',?5)",
                    params![step,run,kind,ordinal,hash.as_slice()])?;
                (step, 1)
            };
            let attempt=Uuid::new_v4();
            db.execute("INSERT INTO inference_attempts(id,organization_step_id,attempt_no,transport_state,accounting_state,reserve_nanos,reserved_at,pricing_revision)
                VALUES (?1,?2,?3,'reserved','outstanding',?4,?5,?6)", params![attempt.to_string(),step,attempt_no,reserve,now(),pricing])?;
            Ok(super::runs::Reservation::Reserved(attempt))
        }).await
    }

    pub async fn settle_organization(
        &self,
        attempt: Uuid,
        sent: bool,
        failure: Option<&'static str>,
        usage: Option<Usage>,
        output: Option<Value>,
    ) -> Result<Option<Uuid>> {
        self.write(move |db| {
            let id=attempt.to_string();
            if !settle_attempt(db,&id,now(),sent,failure,usage.as_ref())?{return Ok(None);}
            let receipt=output.as_ref().map(|_|Uuid::new_v4());
            db.execute("UPDATE organization_steps SET state=?2, failure_code=?3, output_json=?4,receipt=?5
                    WHERE id=(SELECT organization_step_id FROM inference_attempts WHERE id=?1) AND state='claimed'",
                    params![id, if output.is_some() {"awaitingValidation"} else {"failed"},failure,output.map(|v|v.to_string()),receipt.map(|id|id.to_string())])?;
            Ok(receipt)
        }).await
    }

    pub async fn organization_verdict(
        &self,
        run: Uuid,
        receipt: Uuid,
        accepted: bool,
    ) -> Result<bool> {
        self.write(move |db| Ok(db.execute("UPDATE organization_steps SET state=CASE WHEN ?3 THEN 'validated' ELSE 'failed' END,
           output_json=CASE WHEN ?3 THEN output_json ELSE NULL END,failure_code=CASE WHEN ?3 THEN NULL ELSE 'proposalVerdictRejected' END
           WHERE run_id=?1 AND receipt=?2 AND state='awaitingValidation'",
           params![run.to_string(),receipt.to_string(),accepted])?==1)).await
    }

    pub async fn finish_organization(&self, run: Uuid, error: &'static str) -> Result<()> {
        self.write(move |db| {
            db.execute("UPDATE organization_steps SET state='interrupted' WHERE run_id=?1 AND state='awaitingValidation'",[run.to_string()])?;
            db.execute("UPDATE organization_runs SET state=?2,finished_at=?3,stop_reason=?4 WHERE id=?1 AND state='running'",
                params![run.to_string(),if error=="cancelled" {"cancelled"} else {"failed"},now(),error])?;
            Ok(())
        }).await
    }

    pub async fn publish_organization(
        &self,
        run: Uuid,
        folders: Vec<Value>,
        choices: Vec<Value>,
        inherited: Vec<Value>,
        partial: bool,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<Uuid> {
        self.write(move |db| {
            let run=run.to_string();
            let id=Uuid::new_v4();
            let plan=id.to_string();
            let stale: bool=db.query_row("SELECT EXISTS(SELECT 1 FROM organization_members m JOIN file_versions v ON v.id=m.file_version_id
                JOIN files f ON f.id=m.file_id WHERE m.run_id=?1 AND (f.removed_at IS NOT NULL OR v.superseded_at IS NOT NULL
                OR (m.disposition IN ('eligible','inherited') AND (m.analysis_result_id IS NULL OR m.source_sha256 IS NOT v.source_sha256))))",
                [&run],|r|r.get(0))?;
            if stale { return Err(Error::Unavailable); }
            db.execute("INSERT INTO organization_plans(id,run_id,completeness,created_at) VALUES (?1,?2,?3,?4)",
                params![plan,run,if partial {"partial"} else {"complete"},now()])?;
            let mut pending=folders;
            let mut added=std::collections::HashSet::new();
            while !pending.is_empty() {
                let prior=pending.len();
                let mut deferred=Vec::new();
                for folder in pending {
                    if folder["parent"].as_str().is_some_and(|parent|!added.contains(parent)) { deferred.push(folder); continue; }
                    let key=folder["id"].as_str().ok_or(Error::Unavailable)?;
                    db.execute("INSERT INTO organization_folders(plan_id,id,parent_id,segment,kind,origin,model_json,directory_identity) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![plan,key,folder["parent"].as_str(),folder["name"].as_str(),folder["kind"].as_str().unwrap_or("create"),folder["origin"].as_str().unwrap_or("model"),folder.to_string(),folder["identity"].as_array().map(|values|values.iter().filter_map(|v|v.as_u64().and_then(|v|u8::try_from(v).ok())).collect::<Vec<_>>())])?;
                    added.insert(key.to_owned());
                }
                if deferred.len()==prior { return Err(Error::Unavailable); }
                pending=deferred;
            }
            db.execute("INSERT INTO organization_items(plan_id,run_id,member_ordinal,disposition)
                SELECT ?1,run_id,ordinal,CASE disposition WHEN 'inherited' THEN 'inherited' WHEN 'eligible' THEN 'reasoningIncomplete' ELSE 'held' END FROM organization_members WHERE run_id=?2",
                params![plan,run])?;
            let mut steps=db.prepare("SELECT json_extract(j.value,'$.f'),s.id FROM organization_steps s,json_each(s.output_json,'$.choices') j
                WHERE s.run_id=?1 AND s.state IN ('validated','reused') AND s.kind IN ('direct','assign')")?;
            let steps=steps.query_map([&run],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?
                .collect::<std::result::Result<std::collections::HashMap<_,_>,_>>()?;
            for choice in choices {
                db.execute("UPDATE organization_items SET disposition=?3,reason=?4,target_folder_id=?5,suggested_stem=?6,step_id=?8,explicit_operation=?9,use_stem=(?9 AND ?6 IS NOT NULL)
                    WHERE plan_id=?1 AND member_ordinal=(SELECT ordinal FROM organization_members WHERE run_id=?2 AND alias=?7)",
                    params![plan,run,choice["k"].as_str(),choice["r"].as_str(),choice["d"].as_str(),choice["n"].as_str(),choice["f"].as_str(),steps.get(choice["f"].as_str().ok_or(Error::Unavailable)?),choice["explicit"]==true])?;
            }
            for row in inherited{
                db.execute("UPDATE organization_items SET decision=?3,target_folder_id=?4,suggested_stem=?5,use_stem=?6
                    WHERE plan_id=?1 AND member_ordinal=(SELECT ordinal FROM organization_members WHERE run_id=?2 AND file_id=?7) AND disposition='inherited'",
                    params![plan,run,row["decision"].as_str(),row["folder"].as_str(),row["stem"].as_str(),row["useStem"].as_bool(),row["file"].as_str()])?;
            }
            if !claim() { return Err(Error::Unavailable); }
            let changed=db.execute("UPDATE organization_runs SET state=?2, finished_at=?3 WHERE id=?1 AND state='running'",
                params![run,if partial {"partial"} else {"completed"},now()])?;
            if changed!=1 { return Err(Error::Unavailable); }
            Ok(id)
        }).await
    }

    pub async fn current_organization_id(&self, workspace: String) -> Result<Option<String>> {
        self.read(move |db| {
            Ok(db.query_row(
            "SELECT p.id FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
            WHERE r.workspace_id=?1 ORDER BY p.rowid DESC LIMIT 1", [workspace], |row| row.get(0)
        ).optional()?)
        })
        .await
    }

    pub async fn read_organization(
        &self,
        workspace: String,
        id: Option<Uuid>,
    ) -> Result<Option<Value>> {
        self.read(move |db| {
            let Some((plan,run,revision,approved,completeness))=db.query_row(
                "SELECT p.id,p.run_id,p.edit_revision,p.approved_at,p.completeness FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                 WHERE r.workspace_id=?1 AND (?2 IS NULL OR p.id=?2) ORDER BY p.rowid DESC LIMIT 1",
                 params![workspace,id.map(|v|v.to_string())],
                 |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,String>(4)?))).optional()? else { return Ok(None) };
            let mut query=db.prepare("SELECT id,parent_id,segment,model_json,kind FROM organization_folders WHERE plan_id=?1 ORDER BY rowid")?;
            let folders=query.query_map([&plan],|r| {
                let model=r.get::<_,Option<String>>(3)?.and_then(|v|serde_json::from_str::<Value>(&v).ok());
                Ok(json!({"id":r.get::<_,String>(0)?,"parent":r.get::<_,Option<String>>(1)?,"name":r.get::<_,String>(2)?,"why":model.and_then(|v|v["why"].as_str().map(str::to_owned)),"kind":r.get::<_,String>(4)?}))
            })?.collect::<std::result::Result<Vec<_>,_>>()?;
            let mut query=db.prepare(&format!("SELECT m.file_id,m.file_version_id,m.display_name,i.disposition,COALESCE(i.reason,m.hold_reason),i.target_folder_id,i.suggested_stem,
                i.edited_folder_id,i.destination_edited,i.edited_stem,i.use_stem,i.decision,
                (v.superseded_at IS NOT NULL OR f.removed_at IS NOT NULL OR (m.result_id_at_capture IS NOT NULL AND m.analysis_result_id IS NULL)),i.explicit_operation, (i.decision='accepted' OR ({INCLUDED_SUGGESTION}))
                FROM organization_items i JOIN organization_members m ON m.run_id=i.run_id AND m.ordinal=i.member_ordinal
                JOIN file_versions v ON v.id=m.file_version_id JOIN files f ON f.id=m.file_id WHERE i.plan_id=?1 ORDER BY m.ordinal"))?;
            let rows=query.query_map([&plan],|r| Ok(json!({
                "file":r.get::<_,String>(0)?,"version":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,"kind":r.get::<_,String>(3)?,
                "reason":r.get::<_,Option<String>>(4)?,"folder":if r.get::<_,bool>(8)? {r.get::<_,Option<String>>(7)?} else {r.get::<_,Option<String>>(5)?},
                "stem":r.get::<_,Option<String>>(9)?.or(r.get::<_,Option<String>>(6)?),"useStem":r.get::<_,bool>(10)?,
                "decision":r.get::<_,String>(11)?,"stale":r.get::<_,bool>(12)?,"explicitOperation":r.get::<_,bool>(13)?,"included":r.get::<_,bool>(14)?
            })))?.collect::<std::result::Result<Vec<_>,_>>()?;
            Ok(Some(json!({"id":plan,"run":run,"revision":revision,"approved":approved.is_some(),"partial":completeness=="partial" || db.query_row("SELECT s.status!='complete' FROM organization_runs r JOIN discovery_runs s ON s.id=r.scan_id WHERE r.id=?1",[&run],|row|row.get::<_,bool>(0))?,"folders":folders,"rows":rows})))
        }).await
    }
}

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub async fn edit_organization(
        &self,
        workspace: String,
        plan: Uuid,
        revision: i64,
        file: Uuid,
        folder: Option<String>,
        stem: Option<String>,
        decision: &'static str,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move|db|{
            let plan=plan.to_string();
            let changed=db.execute("UPDATE organization_plans SET edit_revision=edit_revision+1 WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL
                AND rowid=(SELECT p.rowid FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                    WHERE r.workspace_id=?3 ORDER BY p.rowid DESC LIMIT 1)",params![plan,revision,workspace])?;
            if changed!=1 || !claim(){return Err(Error::Unavailable);}
            let changed=db.execute("UPDATE organization_items SET edited_folder_id=?2,destination_edited=1,edited_stem=?3,use_stem=(?3 IS NOT NULL),
                decision=?4,edited_at=?5 WHERE plan_id=?1 AND member_ordinal=(SELECT m.ordinal FROM organization_members m JOIN organization_plans p ON m.run_id=p.run_id
                WHERE p.id=?1 AND m.file_id=?6 AND m.disposition='eligible')",
                params![plan,folder,stem,decision,now(),file.to_string()])?;
            if changed!=1{return Err(Error::Unavailable);}
            Ok(())
        }).await
    }

    pub async fn repair_organization(
        &self,
        workspace: String,
        plan: Uuid,
        revision: i64,
        excluded: Vec<Uuid>,
        live: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move |db| {
            let plan = plan.to_string();
            let changed = db.execute("UPDATE organization_plans SET edit_revision=edit_revision+1
                WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL AND rowid=(
                SELECT p.rowid FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                WHERE r.workspace_id=?3 ORDER BY p.rowid DESC LIMIT 1)",
                params![plan,revision,workspace])?;
            if changed != 1 || !live() { return Err(Error::Unavailable); }
            let mut reject = db.prepare_cached(&format!("UPDATE organization_items AS i SET decision='rejected', edited_at=?3
                WHERE plan_id=?1 AND (decision='accepted' OR ({INCLUDED_SUGGESTION})) AND member_ordinal=(
                SELECT m.ordinal FROM organization_members m JOIN organization_plans p ON p.run_id=m.run_id
                WHERE p.id=?1 AND m.file_id=?2)"))?;
            for file in excluded {
                if reject.execute(params![plan,file.to_string(),now()])? != 1 { return Err(Error::Unavailable); }
            }
            Ok(())
        }).await
    }

    pub async fn organization_plan_scan(&self, plan: Uuid) -> Result<i64> {
        self.read(move|db|Ok(db.query_row("SELECT r.scan_id FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id WHERE p.id=?1",
            [plan.to_string()],|r|r.get(0))?)).await
    }

    pub async fn organization_proofs(
        &self,
        plan: Uuid,
    ) -> Result<std::collections::HashMap<String, (String, [u8; 32])>> {
        self.read(move|db|{
            let mut stmt=db.prepare("SELECT m.file_id,m.file_version_id,m.source_sha256,
                (v.superseded_at IS NOT NULL OR f.removed_at IS NOT NULL OR m.source_sha256 IS NOT v.source_sha256 OR m.analysis_result_id IS NULL)
                FROM organization_members m JOIN organization_plans p ON p.run_id=m.run_id
                JOIN file_versions v ON v.id=m.file_version_id JOIN files f ON f.id=m.file_id JOIN organization_items i ON i.plan_id=p.id AND i.member_ordinal=m.ordinal WHERE p.id=?1 AND i.decision='accepted'")?;
            let mut rows=stmt.query([plan.to_string()])?;
            let mut proof=std::collections::HashMap::new();
            while let Some(row)=rows.next()?{
                if row.get::<_,bool>(3)?{continue;}
                let hash=row.get::<_,Vec<u8>>(2)?.try_into().map_err(|_|Error::Unavailable)?;
                proof.insert(row.get(0)?,(row.get(1)?,hash));
            }
            Ok(proof)
        }).await
    }

    #[cfg(test)]
    pub async fn save_organization_check(
        &self,
        plan: Uuid,
        revision: i64,
        validation: Uuid,
        payload: Value,
        digest: [u8; 32],
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move|db|{
            let plan=plan.to_string();
            let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM organization_plans WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL)",
                params![plan,revision],|r|r.get(0))?;
            if !active || !claim(){return Err(Error::Unavailable);}
            db.execute("DELETE FROM organization_validations WHERE plan_id=?1 AND edit_revision=?2",params![plan,revision])?;
            db.execute("INSERT INTO organization_validations(id,plan_id,edit_revision,schema_version,observed_at,facts_sha256,status,facts_json)
                VALUES (?1,?2,?3,1,?4,?5,'clear',?6)",params![validation.to_string(),plan,revision,now(),digest.as_slice(),payload.to_string()])?;
            Ok(())
        }).await
    }

    #[cfg(test)]
    pub async fn approve_organization(
        &self,
        plan: Uuid,
        revision: i64,
        validation: Uuid,
        payload: Value,
        digest: [u8; 32],
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move|db|{
            let id=plan.to_string();
            let validation=validation.to_string();
            let stale:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM organization_plans p JOIN organization_members m ON m.run_id=p.run_id
                JOIN file_versions v ON v.id=m.file_version_id JOIN files f ON f.id=m.file_id
                WHERE p.id=?1 AND m.disposition IN ('eligible','inherited') AND (v.superseded_at IS NOT NULL OR f.removed_at IS NOT NULL
                OR m.source_sha256 IS NOT v.source_sha256 OR m.analysis_result_id IS NULL))",[&id],|r|r.get(0))?;
            if stale || !claim(){return Err(Error::Unavailable);}
            let verified:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM organization_validations WHERE id=?1 AND plan_id=?2
                AND edit_revision=?3 AND status='clear' AND facts_sha256=?4 AND facts_json=?5)",
                params![validation,id,revision,digest.as_slice(),payload.to_string()],|row|row.get(0))?;
            if !verified{return Err(Error::Unavailable);}
            let replay:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM organization_plans
                WHERE id=?1 AND edit_revision=?2 AND validation_id=?3 AND approval_sha256=?4 AND approved_at IS NOT NULL)",
                params![id,revision,validation,digest.as_slice()],|r|r.get(0))?;
            if replay{return Ok(());}
            let at=now();
            let changed=db.execute("UPDATE organization_plans SET approved_at=?3,approval_sha256=?4,approval_json=?5,validation_id=?6
                WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL",params![id,revision,at,digest.as_slice(),payload.to_string(),validation])?;
            if changed!=1{return Err(Error::Unavailable);}
            Ok(())
        }).await
    }
}

impl Store {
    pub async fn organization_parent_members(
        &self,
        parent: Uuid,
        workspace: String,
    ) -> Result<std::collections::HashMap<String, (String, Option<String>)>> {
        self.read(move |db| {
            let mut query = db.prepare(
                "SELECT m.file_id,m.file_version_id,m.hold_reason
                 FROM organization_members m JOIN organization_runs r ON r.id=m.run_id
                 WHERE r.id=?1 AND r.workspace_id=?2",
            )?;
            query
                .query_map(params![parent.to_string(), workspace], |row| {
                    Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
                })?
                .collect::<rusqlite::Result<_>>()
                .map_err(Into::into)
        })
        .await
    }

    pub async fn organization_has_possible_sends(&self, parent: Uuid) -> Result<bool> {
        self.read(move |db| {
            Ok(db.query_row(
                "WITH RECURSIVE previous(id) AS (
                SELECT ?1 UNION ALL SELECT r.parent_run_id FROM organization_runs r
                JOIN previous p ON p.id=r.id WHERE r.parent_run_id IS NOT NULL
             ) SELECT EXISTS(
                SELECT 1 FROM inference_attempts a JOIN organization_steps s
                ON s.id=a.organization_step_id JOIN previous p ON p.id=s.run_id
                WHERE a.transport_state NOT IN ('reserved','notSent')
                  AND (s.output_json IS NULL OR s.state NOT IN ('validated','reused','interrupted'))
             )",
                [parent.to_string()],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn organization_parent(
        &self,
        parent: Uuid,
        workspace: String,
        manifest: Value,
    ) -> Result<bool> {
        self.read(move |db| {
            Ok(db
                .query_row(
                    "SELECT manifest_json=?3 FROM organization_runs WHERE id=?1 AND workspace_id=?2
                 AND state IN ('cancelled','failed','interrupted','partial')",
                    params![parent.to_string(), workspace, manifest.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(false))
        })
        .await
    }

    pub async fn reuse_organization_step(
        &self,
        child: Uuid,
        parent: Uuid,
        stage: crate::organization::model::Stage,
        ordinal: i64,
        hash: [u8; 32],
    ) -> Result<Option<(Uuid, Value)>> {
        let kind = stage.key();
        self.write(move|db|{
            let from:Option<(String,String)>=db.query_row("WITH RECURSIVE previous(id) AS (
                SELECT ?1 UNION ALL SELECT r.parent_run_id FROM organization_runs r JOIN previous p ON p.id=r.id WHERE r.parent_run_id IS NOT NULL
                ) SELECT s.id,s.output_json FROM organization_steps s JOIN previous p ON p.id=s.run_id
                WHERE s.kind=?2 AND s.ordinal=?3 AND s.input_digest=?4 AND s.state IN ('validated','reused','interrupted')
                  AND s.output_json IS NOT NULL LIMIT 1",
                params![parent.to_string(),kind,ordinal,hash.as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((previous, output))=from else{return Ok(None)};
            let value=serde_json::from_str(&output).map_err(|_|Error::Unavailable)?;
            let receipt=Uuid::new_v4();
            db.execute("INSERT INTO organization_steps(id,run_id,kind,ordinal,state,input_digest,reused_step_id,output_json,receipt)
                VALUES (?1,?2,?3,?4,'awaitingValidation',?5,?6,?7,?8)",
                params![Uuid::new_v4().to_string(),child.to_string(),kind,ordinal,hash.as_slice(),previous,output,receipt.to_string()])?;
            Ok(Some((receipt,value)))
        }).await
    }

    pub async fn organization_folder_identity(
        &self,
        plan: Uuid,
        folder: String,
    ) -> Result<Option<Vec<u8>>> {
        self.read(move|db|Ok(db.query_row("SELECT directory_identity FROM organization_folders WHERE plan_id=?1 AND id=?2",
            params![plan.to_string(),folder],|row|row.get(0)).optional()?.flatten())).await
    }

    pub async fn add_organization_folder(
        &self,
        workspace: String,
        plan: Uuid,
        revision: i64,
        parent: Option<String>,
        name: String,
        identity: Option<Vec<u8>>,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move|db|{
            let plan=plan.to_string();
            let changed=db.execute("UPDATE organization_plans SET edit_revision=edit_revision+1 WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL
                AND rowid=(SELECT p.rowid FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                    WHERE r.workspace_id=?3 ORDER BY p.rowid DESC LIMIT 1)",params![plan,revision,workspace])?;
            if changed!=1 || !claim(){return Err(Error::Unavailable);}
            let total:i64=db.query_row("SELECT count(*) FROM organization_folders WHERE plan_id=?1",[&plan],|r|r.get(0))?;
            if total>=128{return Err(Error::Unavailable);}
            let mut siblings=db.prepare("SELECT id,segment,kind,origin FROM organization_folders WHERE plan_id=?1 AND parent_id IS ?2")?;
            let siblings=siblings.query_map(params![plan,parent],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?;
            let key=crate::organization::model::name_key(&name);
            for other in siblings{
                let (id,other,kind,origin)=other?;
                if crate::organization::model::name_key(&other)==key {
                    if other==name && identity.is_some() && kind=="create" && origin!="base" {
                        db.execute("UPDATE organization_folders SET kind='existing', directory_identity=?3 WHERE plan_id=?1 AND id=?2",
                            params![plan,id,identity])?;
                        return Ok(());
                    }
                    return Err(Error::Unavailable);
                }
            }
            db.execute("INSERT INTO organization_folders(plan_id,id,parent_id,segment,kind,origin,directory_identity) VALUES (?1,?2,?3,?4,?5,'user',?6)",
                params![plan,Uuid::new_v4().to_string(),parent,name,if identity.is_some(){"existing"}else{"create"},identity])?;
            Ok(())
        }).await
    }
}

impl Store {
    pub async fn organization_base_provenance(
        &self,
        base: Uuid,
    ) -> Result<std::collections::HashMap<String, (String, Option<String>)>> {
        self.read(move|db|{
            let mut stmt=db.prepare("SELECT m.file_id,m.result_id_at_capture,m.location_json FROM organization_members m
                JOIN organization_plans p ON p.run_id=m.run_id WHERE p.id=?1 AND m.result_id_at_capture IS NOT NULL")?;
            let items=stmt.query_map([base.to_string()],|r|Ok((r.get::<_,String>(0)?,(r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?))))?;
            Ok(items.collect::<std::result::Result<_,_>>()?)
        }).await
    }
}

impl Store {
    pub async fn organization_parent_base(
        &self,
        parent: Uuid,
        workspace: String,
    ) -> Result<Option<Uuid>> {
        self.read(move |db| {
            let base: Option<String> = db.query_row(
                "SELECT base_plan_id FROM organization_runs WHERE id=?1 AND workspace_id=?2",
                params![parent.to_string(), workspace],
                |row| row.get(0),
            )?;
            base.map(|id| Uuid::parse_str(&id).map_err(|_| Error::Unavailable))
                .transpose()
        })
        .await
    }
}

impl Store {
    pub async fn accept_organization_moves(
        &self,
        workspace: String,
        plan: Uuid,
        revision: i64,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.write(move|db|{
            let plan=plan.to_string();
            let changed=db.execute("UPDATE organization_plans SET edit_revision=edit_revision+1
                WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL AND rowid=(SELECT p.rowid FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                    WHERE r.workspace_id=?3 ORDER BY p.rowid DESC LIMIT 1)",params![plan,revision,workspace])?;
            if changed!=1 || !claim(){return Err(Error::Unavailable);}
            db.execute(&format!("UPDATE organization_items AS i SET decision='accepted', edited_at=?2
               WHERE plan_id=?1 AND {INCLUDED_SUGGESTION}"),
                params![plan,now()])?;
            Ok(())
        }).await
    }
}

impl Store {
    pub async fn organization_reusable_count(&self, parent: Uuid) -> Result<usize> {
        self.read(move|db|Ok(db.query_row("WITH RECURSIVE previous(id) AS (
            SELECT ?1 UNION ALL SELECT r.parent_run_id FROM organization_runs r JOIN previous p ON p.id=r.id WHERE r.parent_run_id IS NOT NULL
        ) SELECT count(DISTINCT s.kind||':'||s.ordinal) FROM previous p JOIN organization_steps s ON s.run_id=p.id
          WHERE s.state IN ('validated','reused','interrupted') AND s.output_json IS NOT NULL",
          [parent.to_string()],|row|row.get::<_,i64>(0))? as usize)).await
    }
}

impl Store {
    pub(crate) async fn settled_organization_members(
        &self,
        base: Uuid,
    ) -> Result<std::collections::HashMap<String, String>> {
        self.read(move|db|{
            let mut query=db.prepare(
                "SELECT h.file_id,h.expected_version_id FROM filesystem_file_heads h
                  JOIN filesystem_steps s ON s.id=h.apply_step_id
                  JOIN filesystem_runs r ON r.id=s.run_id
                  JOIN file_versions v ON v.id=h.expected_version_id AND v.superseded_at IS NULL
                  WHERE r.plan_id=?1 AND r.kind='apply' AND s.state='done' AND s.verification='verified'"
            )?;
            let rows=query.query_map([base.to_string()],|r|Ok((r.get(0)?,r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }

    pub(crate) async fn organization_created_folders(
        &self,
        base: Uuid,
    ) -> Result<std::collections::HashMap<String, Vec<u8>>> {
        self.read(move |db| {
            let mut query = db.prepare(
                "SELECT s.folder_id,s.created_directory_key FROM filesystem_steps s
                JOIN filesystem_runs r ON r.id=s.run_id WHERE r.plan_id=?1 AND r.kind='apply'
                AND s.kind='mkdir' AND s.state='done' AND s.created_directory_key IS NOT NULL",
            )?;
            let rows = query.query_map([base.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub(crate) async fn bind_current_folder(
        &self,
        workspace: String,
        plan: Uuid,
        revision: i64,
        parts: Vec<(String, Vec<u8>)>,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<Uuid> {
        self.write(move|db|{
            let plan=plan.to_string();
            if !claim() || parts.is_empty() || parts.len()>16{return Err(Error::Unavailable);}
            let changed=db.execute("UPDATE organization_plans SET edit_revision=edit_revision+1
                WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL
                AND rowid=(SELECT p.rowid FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                    WHERE r.workspace_id=?3 ORDER BY p.rowid DESC LIMIT 1)",params![plan,revision,workspace])?;
            if changed!=1{return Err(Error::Unavailable);}
            let mut total:i64=db.query_row("SELECT count(*) FROM organization_folders WHERE plan_id=?1",[&plan],|r|r.get(0))?;
            let mut parent:Option<String>=None;
            for (segment,identity) in parts {
                let mut query=db.prepare_cached("SELECT id,segment,kind,directory_identity FROM organization_folders
                    WHERE plan_id=?1 AND parent_id IS ?2")?;
                let siblings=query.query_map(params![plan,parent],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<Vec<u8>>>(3)?)))?;
                let mut reuse=None;
                for sibling in siblings{
                    let (id,name,kind,seen)=sibling?;
                    if crate::organization::model::name_key(&name)!=crate::organization::model::name_key(&segment){continue;}
                    if name!=segment || kind!="existing" || seen.as_ref()!=Some(&identity) {return Err(Error::Unavailable);}
                    reuse=Some(id);
                }
                if let Some(id)=reuse{parent=Some(id);continue;}
                if total>=128{return Err(Error::Unavailable);}
                let id=Uuid::new_v4().to_string();
                db.execute("INSERT INTO organization_folders(plan_id,id,parent_id,segment,kind,origin,directory_identity)
                    VALUES (?1,?2,?3,?4,'existing','user',?5)",params![plan,id,parent,segment,identity])?;
                parent=Some(id);total+=1;
            }
            Uuid::parse_str(parent.as_deref().ok_or(Error::Unavailable)?).map_err(|_|Error::Unavailable)
        }).await
    }
}

impl Store {
    pub(crate) async fn organization_execution_overlay(
        &self,
        plan: Uuid,
    ) -> Result<(
        Option<i64>,
        Option<String>,
        std::collections::HashSet<String>,
    )> {
        self.read(move|db|{
            let plan=plan.to_string();
            let (actions,run):(Option<i64>,Option<String>)=db.query_row(
                "SELECT json_array_length(p.approval_json,'$.operations'),
                    (SELECT id FROM filesystem_runs WHERE plan_id=p.id AND kind='apply')
                 FROM organization_plans p WHERE id=?1",[&plan],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let mut query=db.prepare("SELECT h.file_id FROM filesystem_file_heads h JOIN filesystem_steps s ON s.id=h.apply_step_id
                JOIN file_versions v ON v.id=h.expected_version_id AND v.superseded_at IS NULL
                WHERE s.run_id=?1 AND s.verification='verified'")?;
            let rows=query.query_map([&run],|r|r.get(0))?;
            Ok((actions,run,rows.collect::<rusqlite::Result<_>>()?))
        }).await
    }

    pub(crate) async fn organization_files(
        &self,
        workspace: String,
        identities: Vec<(Vec<u8>, Vec<u8>)>,
    ) -> Result<Vec<Option<(String, String)>>> {
        self.read(move |db| {
            let mut query = db.prepare_cached(
                "SELECT f.id,v.id FROM files f JOIN file_versions v ON v.file_id=f.id
                WHERE f.workspace_id=?1 AND f.object_key=?2 AND v.stat_stamp=?3
                AND f.removed_at IS NULL AND v.superseded_at IS NULL",
            )?;
            identities
                .into_iter()
                .map(|(object, stamp)| {
                    Ok(query
                        .query_row(params![workspace, object, stamp], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })
                        .optional()?)
                })
                .collect()
        })
        .await
    }
}
