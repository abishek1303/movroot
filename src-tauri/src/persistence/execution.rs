use super::{Error, Result, Store, now};
use crate::{
    device::mutation::Observation,
    execution::{
        contracts::{Action, Batch, Folder, Move, Request},
        plan::decode,
    },
};
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

fn path(path: &str) -> String {
    serde_json::json!(path.split('/').collect::<Vec<_>>()).to_string()
}

fn leaf(json: &str) -> Result<String> {
    let parts: Vec<String> = serde_json::from_str(json).map_err(|_| Error::Unavailable)?;
    let joined = parts.join("/");
    if crate::device::mutation::existing_components(&joined)
        .map_err(|_| Error::Unavailable)?
        .len()
        != parts.len()
    {
        return Err(Error::Unavailable);
    }
    Ok(joined)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_path(path: &str) -> String {
    let parts = path.split('/').collect::<Vec<_>>();
    serde_json::json!(&parts[..parts.len() - 1]).to_string()
}

fn proofs(value: &str) -> Result<crate::device::mutation::Parents> {
    serde_json::from_str(value).map_err(|_| Error::Unavailable)
}
fn encode_proofs(value: &crate::device::mutation::Parents) -> String {
    serde_json::json!(value).to_string()
}

#[cfg(windows)]
fn raw_name(name: &str) -> Vec<u8> {
    name.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[cfg(not(windows))]
fn raw_name(name: &str) -> Vec<u8> {
    name.as_bytes().to_vec()
}

fn suffix(name: &str) -> Option<&str> {
    std::path::Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
}

fn path_key(path: &str) -> String {
    path.split('/')
        .map(crate::organization::model::name_key)
        .collect::<Vec<_>>()
        .join("/")
}

fn overlaps(paths: &std::collections::BTreeSet<String>, path: &str) -> bool {
    let key = path_key(path);
    if paths.contains(&key)
        || key
            .match_indices('/')
            .any(|(offset, _)| paths.contains(&key[..offset]))
    {
        return true;
    }
    let prefix = format!("{key}/");
    paths
        .range(prefix.clone()..)
        .next()
        .is_some_and(|entry| entry.starts_with(&prefix))
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn execution_batch(&self, workspace: String, action: Action) -> Result<Batch> {
        self.execution_candidate(workspace, action, None).await
    }

    pub(crate) async fn execution_candidate(
        &self,
        workspace: String,
        action: Action,
        candidate: Option<(String, Vec<u8>, String)>,
    ) -> Result<Batch> {
        self.read(move |db| {
            let (plan_id, apply_id) = match action {
                Action::Apply { plan_id, .. } => (plan_id.to_string(), None),
                Action::Undo { apply_run_id } => {
                    let id = apply_run_id.to_string();
                    let plan = db.query_row(
                        "SELECT plan_id FROM filesystem_runs WHERE id=?1 AND workspace_id=?2 AND kind='apply' AND state<>'running'",
                        params![id, workspace], |row| row.get(0)
                    )?;
                    (plan, Some(id))
                }
            };
            let (saved, approval, scan, revision, validation): (String, Vec<u8>, i64, i64, String) =
            if let Some((payload, digest, validation)) = candidate {
                let (scan, revision) = db.query_row(
                    "SELECT r.scan_id,p.edit_revision FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                     WHERE p.id=?1 AND r.workspace_id=?2 AND p.approved_at IS NULL",
                     params![plan_id, workspace], |row| Ok((row.get(0)?, row.get(1)?)))?;
                (payload, digest, scan, revision, validation)
            } else {
                db.query_row(
                "SELECT p.approval_json,p.approval_sha256,r.scan_id,p.edit_revision,p.validation_id
                 FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                 JOIN organization_validations v ON v.id=p.validation_id AND v.plan_id=p.id
                 WHERE p.id=?1 AND r.workspace_id=?2 AND p.approved_at IS NOT NULL
                   AND v.status='clear' AND v.edit_revision=p.edit_revision AND v.schema_version=1
                   AND p.approval_json=v.facts_json AND p.approval_sha256=v.facts_sha256",
                params![plan_id, workspace],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            )?
            };
            let plan = decode(&saved, &approval).map_err(|_| Error::Unavailable)?;
            if plan.plan_id.to_string() != plan_id || plan.workspace_id.to_string() != workspace
                || plan.scan_id != scan || plan.edit_revision != revision
                || plan.validation_id.to_string() != validation {
                return Err(Error::Unavailable);
            }
            let mut moves = Vec::new();
            let mut folders = Vec::new();
            match action {
                Action::Apply { edit_revision, .. } => {
                    if revision != edit_revision {
                        return Err(Error::Incompatible);
                    }
                    let nodes=plan.folders.iter().map(|node|(node.folder_id,node)).collect::<std::collections::HashMap<_,_>>();
                    let mut folder_paths=std::collections::HashMap::new();
                    for node in &plan.folders {
                        let mut names=vec![node.segment.as_str()];
                        let mut current=node.parent_id;
                        while let Some(id)=current {
                            let parent=nodes.get(&id).ok_or(Error::Unavailable)?;
                            names.push(&parent.segment);
                            current=parent.parent_id;
                        }
                        names.reverse();
                        let path=names.join("/");
                        folder_paths.insert(node.folder_id,path.clone());
                        folders.push(Folder { id:node.folder_id,path,approval_identity: match &node.expected_directory {
                            crate::organization::plan::DirectoryExpectation::Missing=>None,
                            crate::organization::plan::DirectoryExpectation::Existing {identity}=>Some(identity.clone())
                        }});
                    }
                    folders.sort_by_key(|folder|(folder.path.matches('/').count(),folder.id));
                    let mut query = db.prepare(
                        "SELECT f.object_key,v.stat_stamp,v.source_sha256,f.name_key,s.display_name,
                            f.parent_path_json,f.parent_proofs_json,s.location_json
                         FROM files f JOIN file_versions v ON v.file_id=f.id
                         JOIN discovery_run_files s ON s.file_version_id=v.id AND s.scan_id=?4
                         JOIN organization_members m ON m.file_version_id=v.id
                         JOIN organization_items i ON i.run_id=m.run_id AND i.member_ordinal=m.ordinal AND i.plan_id=?5
                         WHERE f.id=?1 AND v.id=?2 AND f.workspace_id=?3 AND f.removed_at IS NULL
                         AND v.superseded_at IS NULL AND i.decision='accepted'"
                    )?;
                    for operation in plan.operations {
                        let file = operation.file_id.to_string();
                        let version = operation.version_id.to_string();
                        let (object,stamp,digest,raw,display,parent,chain,archived):(Vec<u8>,Vec<u8>,Vec<u8>,Vec<u8>,String,String,String,Option<String>) =
                            query.query_row(params![file,version,workspace,scan,plan_id],|r|Ok((
                                r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)))?;
                        let hex: String=digest.iter().map(|byte|format!("{byte:02x}")).collect();
                        let mut parts:Vec<String>=serde_json::from_str(&parent).map_err(|_|Error::Unavailable)?;
                        parts.push(display.clone());
                        let from=parts.join("/");
                        let to=match operation.destination_folder_id {
                            Some(id)=>format!("{}/{}",folder_paths.get(&id).ok_or(Error::Unavailable)?,operation.target_name),
                            None=>operation.target_name,
                        };
                        if hex!=operation.source_sha256 || raw!=raw_name(&display)
                           || crate::device::mutation::existing_components(&from).is_err()
                           || suffix(&from)!=suffix(&to)
                           || archived.as_ref().map_or(parts.len()!=1,|entry|entry!=&path(&from))
                           || (parent_path(&from)==parent_path(&to) && crate::organization::model::name_key(name(&from))==crate::organization::model::name_key(name(&to))) {
                           return Err(Error::Incompatible);
                        }
                        moves.push(Move {file,version,object,stamp,digest:digest.try_into().map_err(|_|Error::Unavailable)?,
                            from,to,inverse:None,from_parents:proofs(&chain)?,to_parents:Vec::new()});
                    }
                }
                Action::Undo { .. } => {
                    let mut query = db.prepare(
                        "SELECT f.id,v.id,f.object_key,v.stat_stamp,v.source_sha256,s.to_path_json,s.from_path_json,s.id,s.to_parents_json,s.from_parents_json
                         FROM filesystem_steps s JOIN filesystem_file_heads h ON h.apply_step_id=s.id
                         JOIN files f ON f.id=h.file_id JOIN file_versions v ON v.id=h.expected_version_id AND v.file_id=f.id
                         WHERE s.run_id=?1 AND s.state='done' AND s.verification='verified'
                         AND f.workspace_id=?2 AND f.removed_at IS NULL
                         AND v.superseded_at IS NULL ORDER BY s.ordinal DESC"
                    )?;
                    let mut rows = query.query(params![apply_id, workspace])?;
                    while let Some(row) = rows.next()? {
                        let digest: Vec<u8> = row.get(4)?;
                        moves.push(Move { file:row.get(0)?,version:row.get(1)?,object:row.get(2)?,stamp:row.get(3)?,
                            digest:digest.try_into().map_err(|_| Error::Unavailable)?,
                            from:leaf(&row.get::<_,String>(5)?)?,to:leaf(&row.get::<_,String>(6)?)?,
                            inverse:Some(row.get(7)?),from_parents:proofs(&row.get::<_,String>(8)?)?,to_parents:proofs(&row.get::<_,String>(9)?)? });
                    }
                }
            }
            Ok(Batch { plan:plan_id, validation, revision, approval, apply:apply_id, moves, folders })
        }).await
    }

    #[cfg(test)]
    pub(crate) async fn admit_execution(
        &self,
        run: Uuid,
        workspace: String,
        request: Request,
        batch: &Batch,
        auth: [u8; 32],
    ) -> Result<Vec<i64>> {
        self.admit_checked_execution(run, workspace, request, batch, auth, None, || true)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn admit_checked_execution(
        &self,
        run: Uuid,
        workspace: String,
        request: Request,
        batch: &Batch,
        auth: [u8; 32],
        candidate: Option<String>,
        live: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<Vec<i64>> {
        let process = self.process.to_string();
        let Batch {
            plan,
            validation,
            revision,
            approval,
            apply,
            moves,
            ..
        } = batch;
        let (plan, validation, revision, approval, apply, moves) = (
            plan.clone(),
            validation.clone(),
            *revision,
            approval.clone(),
            apply.clone(),
            moves.clone(),
        );
        let creating = batch
            .folders
            .iter()
            .filter(|folder| folder.approval_identity.is_none())
            .map(|folder| folder.path.clone())
            .collect::<Vec<_>>();
        let kind = if apply.is_some() { "undo" } else { "apply" };
        self.write(move |db| {
            {
                let mut query=db.prepare_cached("SELECT s.file_id,s.from_path_json,s.to_path_json
                    FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
                    WHERE r.workspace_id=?1 AND s.state IN ('intent','needsReview') LIMIT 10129")?;
                let mut pending=query.query([&workspace])?;
                let mut paths=std::collections::BTreeSet::new();
                let mut files=std::collections::HashSet::new();
                let mut count=0;
                while let Some(row)=pending.next()?{
                    count+=1;
                    if count>10128{return Err(Error::Busy);}
                    let file:Option<String>=row.get(0)?;
                    let from:Option<String>=row.get(1)?;
                    if let Some(file)=file{files.insert(file);}
                    if let Some(from)=from{paths.insert(path_key(&leaf(&from)?));}
                    paths.insert(path_key(&leaf(&row.get::<_,String>(2)?)?));
                }
                if !paths.is_empty() && (moves.iter().any(|m|files.contains(&m.file)||overlaps(&paths,&m.from)||overlaps(&paths,&m.to))
                    || creating.iter().any(|folder|overlaps(&paths,folder))){
                    return Err(Error::Busy);
                }
            }
            if !live() {return Err(Error::Unavailable);}
            if kind == "apply" {
                let current: bool = db.query_row(
                    "SELECT p.id=?2 AND p.edit_revision=?3 FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                     WHERE r.workspace_id=?1 ORDER BY p.rowid DESC LIMIT 1",
                    params![workspace,plan,revision], |row| row.get(0))?;
                if !current {return Err(Error::Incompatible);}
            }
            if let Some(payload) = candidate {
                db.execute("INSERT INTO organization_validations(id,plan_id,edit_revision,schema_version,observed_at,facts_sha256,status,facts_json)
                    VALUES (?1,?2,?3,1,?4,?5,'clear',?6)",params![validation,plan,revision,now(),approval,payload])?;
                let changed = db.execute("UPDATE organization_plans SET approved_at=?4,approval_sha256=?5,approval_json=?6,validation_id=?7
                    WHERE id=?1 AND edit_revision=?2 AND approved_at IS NULL AND run_id IN (SELECT id FROM organization_runs WHERE workspace_id=?3)",
                    params![plan,revision,workspace,now(),approval,payload,validation])?;
                if changed != 1 {return Err(Error::Unavailable);}
            }
            let run=run.to_string();
            let inserted=db.execute(
                "INSERT INTO filesystem_runs(id,request_id,workspace_id,plan_id,approval_sha256,edit_revision,validation_id,kind,apply_run_id,state,process_id,policy_version,
                authorization_sha256,origin_scope_id,origin_listing_generation,authorized_at)
                SELECT ?1,?2,?3,p.id,p.approval_sha256,p.edit_revision,p.validation_id,?7,?8,'running',?9,1,?10,?11,?12,?13
                FROM organization_plans p JOIN organization_runs r ON r.id=p.run_id
                WHERE p.id=?4 AND r.workspace_id=?3 AND p.approval_sha256=?5 AND p.edit_revision=?6 AND p.validation_id=?14",
                params![run,request.request_id.to_string(),workspace,plan,approval,revision,kind,apply,process,auth.as_slice(),request.binding.scope_id.to_string(),request.binding.listing_generation.to_string(),now(),validation])?;
            if inserted!=1 {return Err(Error::Unavailable);}
            let mut ids=Vec::with_capacity(moves.len());
            let mut insert=db.prepare_cached(
                    "INSERT INTO filesystem_steps(run_id,ordinal,kind,file_id,source_version_id,source_object_key,source_stamp,source_sha256,from_path_json,to_path_json,
                      inverse_of_step_id,previous_apply_step_id,state)
                     SELECT ?1,?2,'move',f.id,v.id,f.object_key,v.stat_stamp,v.source_sha256,?8,?9,?10,
                         CASE WHEN h.expected_version_id=v.id THEN h.apply_step_id END,'queued'
                     FROM files f JOIN file_versions v ON v.file_id=f.id
                     LEFT JOIN filesystem_file_heads h ON h.file_id=f.id
                     WHERE f.id=?3 AND v.id=?4 AND f.workspace_id=?5 AND v.stat_stamp=?6 AND v.source_sha256=?7
                       AND f.object_key=?11 AND f.name_key=?12 AND f.parent_path_json=?13 AND f.parent_proofs_json=?14 AND v.superseded_at IS NULL AND f.removed_at IS NULL
                       AND (?10 IS NULL OR (h.apply_step_id=?10 AND h.expected_version_id=v.id))
                     RETURNING id")?;
            for (ordinal,item) in moves.iter().enumerate() {
                let id=insert.query_row(
                    params![run,ordinal as i64,item.file,item.version,workspace,item.stamp,item.digest.as_slice(),path(&item.from),path(&item.to),item.inverse,item.object,raw_name(name(&item.from)),parent_path(&item.from),encode_proofs(&item.from_parents)],
                    |row|row.get(0))?;
                ids.push(id);
            }
            Ok(ids)
        }).await
    }

    pub(crate) async fn arm_moves(
        &self,
        steps: Vec<(
            i64,
            crate::device::mutation::Parents,
            crate::device::mutation::Parents,
        )>,
    ) -> Result<()> {
        self.write(move |db| {
            let mut update=db.prepare_cached("UPDATE filesystem_steps AS s SET state='intent',attempted_at=?2,from_parents_json=?3,to_parents_json=?4,
                 parent_step_id=(SELECT p.id FROM filesystem_steps p WHERE p.run_id=s.run_id
                    AND p.kind='mkdir' AND p.state='done' AND p.to_path_json=json_remove(s.to_path_json,'$[#-1]'))
                 WHERE id=?1 AND state='queued' AND EXISTS(
                   SELECT 1 FROM file_versions v JOIN files f ON f.id=v.file_id
                   WHERE v.id=s.source_version_id AND v.superseded_at IS NULL AND f.removed_at IS NULL
                     AND v.stat_stamp=s.source_stamp AND v.source_sha256=s.source_sha256 AND f.object_key=s.source_object_key
                 )")?;
            let at=now();
            for (step,from,to) in steps {
                if update.execute(params![step,at,encode_proofs(&from),encode_proofs(&to)])?!=1 {return Err(Error::Unavailable);}
            }
            Ok(())
        }).await
    }

    pub(crate) async fn record_move(
        &self,
        step: i64,
        item: Move,
        outcome: Outcome,
        recovered: bool,
    ) -> Result<()> {
        self.record_moves(vec![(step, item, outcome)], recovered)
            .await
    }

    pub(crate) async fn record_moves(
        &self,
        rows: Vec<(i64, Move, Outcome)>,
        recovered: bool,
    ) -> Result<()> {
        self.write(move |db| {
            for (step, item, outcome) in rows {
                record(db, step, item, outcome, recovered)?;
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn finish_execution(
        &self,
        run: Uuid,
        state: &'static str,
        reason: Option<&'static str>,
    ) -> Result<()> {
        self.write(move |db| {
            let run=run.to_string();
            db.execute("UPDATE filesystem_steps SET state='skipped',error_code=?2,settled_at=?3 WHERE run_id=?1 AND state='queued'",
                params![run,reason,now()])?;
            let changed=db.execute("UPDATE filesystem_runs SET state=?2,stop_reason=?3,finished_at=?4 WHERE id=?1 AND state='running'",
                params![run,state,reason,now()])?;
            if changed!=1 {return Err(Error::Unavailable);}
            Ok(())
        }).await
    }
}

pub(crate) enum Outcome {
    Done(Observation),
    Skipped(&'static str),
    Failed(&'static str),
    Review(&'static str),
}

fn record(
    db: &Transaction<'_>,
    step: i64,
    item: Move,
    outcome: Outcome,
    recovered: bool,
) -> Result<()> {
    if let Outcome::Done(observation) = outcome {
        return settle(db, step, item, observation, recovered);
    }
    let (state, code) = match outcome {
        Outcome::Done(_) => unreachable!(),
        Outcome::Skipped(code) => ("skipped", code),
        Outcome::Failed(code) => ("failed", code),
        Outcome::Review(code) => ("needsReview", code),
    };
    let changed=db.execute(
                "UPDATE filesystem_steps SET state=?2,error_code=?3,settled_at=?4,observed_at=?4,
                    verification=CASE WHEN ?2='needsReview' THEN 'uncertain' ELSE 'verified' END,evidence_origin=?5
                 WHERE id=?1 AND state IN ('queued','intent','needsReview') AND error_code IS NOT 'unexpectedMutation'",
                params![step,state,code,now(),if recovered {"recovered"} else {"live"}])?;
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn settle(
    db: &Transaction<'_>,
    step: i64,
    item: Move,
    observed: Observation,
    recovered: bool,
) -> Result<()> {
    if observed.object != item.object || observed.digest != item.digest {
        return Err(Error::Unavailable);
    }
    let inverse: Option<i64> = db.query_row(
        "SELECT inverse_of_step_id FROM filesystem_steps
         WHERE id=?1 AND state IN ('intent','needsReview') AND error_code IS NOT 'unexpectedMutation'
            AND file_id=?2 AND source_version_id=?3 AND source_sha256=?4 AND to_path_json=?5",
        params![step,item.file,item.version,item.digest.as_slice(),path(&item.to)],
        |row| row.get(0))?;
    let at = now();
    let changed=db.execute("UPDATE file_versions SET superseded_at=?2 WHERE id=?1 AND superseded_at IS NULL AND file_id=?3 AND stat_stamp=?4 AND source_sha256=?5",
        params![item.version,at,item.file,item.stamp,item.digest.as_slice()])?;
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    let version = Uuid::new_v4().to_string();
    db.execute("INSERT INTO file_versions(id,file_id,revision,stat_stamp,preparation_suffix,source_sha256,observed_at)
                SELECT ?2,file_id,revision+1,?3,preparation_suffix,source_sha256,?4 FROM file_versions WHERE id=?1",
        params![item.version,version,observed.stamp,at])?;
    let changed = db.execute(
        "UPDATE files SET name_key=?2,display_name=?3,extension=?4,size_bytes=?5,last_seen_at=?6
         ,parent_key=?9,parent_path_json=?10,parent_proofs_json=?11
        WHERE id=?1 AND object_key=?7 AND name_key=?8 AND removed_at IS NULL AND parent_path_json=?12 AND parent_proofs_json=?13",
        params![
            item.file,
            raw_name(name(&item.to)),
            name(&item.to),
            suffix(&item.to),
            observed.size.and_then(|size| i64::try_from(size).ok()),
            at,
            item.object,
            raw_name(name(&item.from)),
            item.to_parents.last().cloned().unwrap_or_default(), parent_path(&item.to), encode_proofs(&item.to_parents),
            parent_path(&item.from),encode_proofs(&item.from_parents)
        ],
    )?;
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    db.execute(
        "DELETE FROM analysis_results WHERE file_version_id=?1 AND state='staged'",
        [&item.version],
    )?;
    db.execute("INSERT INTO relocated_analysis_results(file_version_id,analysis_result_id,filesystem_step_id)
        SELECT ?2,id,?3 FROM analysis_results WHERE file_version_id=?1 AND state='published'
        UNION SELECT ?2,analysis_result_id,?3 FROM relocated_analysis_results WHERE file_version_id=?1",
        params![item.version,version,step])?;
    db.execute("UPDATE filesystem_steps SET state='done',result_version_id=?2,settled_at=?3,observed_at=?3,
        observed_from_json='{\"kind\":\"absent\"}',observed_to_json=?4,verification='verified',evidence_origin=?5,error_code=NULL WHERE id=?1",
        params![step,version,at,serde_json::json!({"kind":"proved","object":observed.object,"stamp":observed.stamp,"digest":observed.digest}).to_string(),
            if recovered {"recovered"}else{"live"}])?;
    let head = if recovered {
        None
    } else if let Some(inverse) = inverse {
        db.query_row(
            "SELECT previous_apply_step_id FROM filesystem_steps WHERE id=?1 AND file_id=?2",
            params![inverse, item.file],
            |row| row.get(0),
        )?
    } else {
        Some(step)
    };
    if let Some(head) = head {
        db.execute("INSERT INTO filesystem_file_heads VALUES (?1,?2,?3)
             ON CONFLICT(file_id) DO UPDATE SET apply_step_id=excluded.apply_step_id,expected_version_id=excluded.expected_version_id",
            params![item.file,head,version])?;
    } else {
        db.execute(
            "DELETE FROM filesystem_file_heads WHERE file_id=?1",
            [item.file],
        )?;
    }
    Ok(())
}

impl Store {
    pub(crate) async fn pending_moves(&self, root: Vec<u8>) -> Result<Vec<(i64, Move)>> {
        self.read(move |db| {
            let mut statement = db.prepare(
                "SELECT s.id,s.file_id,s.source_version_id,s.source_object_key,s.source_stamp,s.source_sha256,
                        s.from_path_json,s.to_path_json,s.inverse_of_step_id,s.from_parents_json,s.to_parents_json
                 FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
                 JOIN workspaces w ON w.id=r.workspace_id
                 WHERE w.root_key=?1 AND r.state='interrupted' AND s.kind='move'
                   AND s.state IN ('intent','needsReview') AND s.error_code IS NOT 'unexpectedMutation'
                   AND s.from_parents_json IS NOT NULL AND s.to_parents_json IS NOT NULL
                 ORDER BY r.authorized_at,s.ordinal",
            )?;
            let mut rows=statement.query([root])?;
            let mut pending=Vec::new();
            while let Some(row)=rows.next()? {
                let digest: Vec<u8>=row.get(5)?;
                pending.push((row.get(0)?, Move {
                    file:row.get(1)?,version:row.get(2)?,object:row.get(3)?,stamp:row.get(4)?,
                    digest:digest.try_into().map_err(|_| Error::Unavailable)?,
                    from:leaf(&row.get::<_,String>(6)?)?,to:leaf(&row.get::<_,String>(7)?)?,
                    inverse:row.get(8)?,from_parents:proofs(&row.get::<_,String>(9)?)?,to_parents:proofs(&row.get::<_,String>(10)?)?,
                }));
            }
            Ok(pending)
        }).await
    }

    pub(crate) async fn prior_execution(
        &self,
        workspace: String,
        request: Request,
    ) -> Result<Option<Uuid>> {
        self.read(move |db| {
            let receipt: Option<(String, String, String, String, String, i64, Option<String>)> = db.query_row(
                "SELECT id,kind,origin_scope_id,origin_listing_generation,plan_id,edit_revision,apply_run_id
                 FROM filesystem_runs WHERE request_id=?1 AND workspace_id=?2",
                params![request.request_id.to_string(),workspace],|row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,
                  row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?)),
            ).optional()?;
            if let Some((id,kind,scope,listing,plan,revision,apply))=receipt {
                let exact=scope==request.binding.scope_id.to_string() && listing==request.binding.listing_generation.to_string()
                    && match request.action {
                        Action::Apply {plan_id, edit_revision}=>kind=="apply" && plan==plan_id.to_string() && revision==edit_revision,
                        Action::Undo { apply_run_id }=>kind=="undo" && apply.as_deref()==Some(&apply_run_id.to_string()),
                    };
                if !exact {return Err(Error::Incompatible);}
                return Ok(Some(Uuid::parse_str(&id).map_err(|_| Error::Unavailable)?));
            }
            if let Action::Apply {plan_id,edit_revision}=request.action {
                let id:Option<String>=db.query_row(
                    "SELECT id FROM filesystem_runs WHERE workspace_id=?1 AND kind='apply' AND plan_id=?2 AND edit_revision=?3",
                    params![workspace,plan_id.to_string(),edit_revision],|row| row.get(0),
                ).optional()?;
                return id.map(|v|Uuid::parse_str(&v).map_err(|_| Error::Unavailable)).transpose();
            }
            Ok(None)
        }).await
    }
}

impl Store {
    pub(crate) async fn execution_belongs(&self, workspace: String, run: Uuid) -> Result<bool> {
        self.read(move |db| Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM filesystem_runs WHERE workspace_id=?1 AND id=?2 AND state<>'running')",
            params![workspace,run.to_string()],|row|row.get(0),
        )?)).await
    }

    pub(crate) async fn close_unresolved_step(
        &self,
        workspace: String,
        run: Uuid,
        step: i64,
    ) -> Result<()> {
        self.write(move |db| {
            let changed=db.execute(
                "UPDATE filesystem_steps SET state='closedUnresolved', resolution_at=?4,
                  resolution_reason='userLeftAsIs',verification='uncertain'
                 WHERE id=?1 AND state='needsReview' AND run_id IN (
                     SELECT id FROM filesystem_runs WHERE id=?2 AND workspace_id=?3 AND state<>'running')",
                params![step,run.to_string(),workspace,now()],
            )?;
            if changed!=1 {return Err(Error::Unavailable);}
            Ok(())
        }).await
    }
}

impl Store {
    pub(crate) async fn arm_directory(
        &self,
        run: Uuid,
        folder: Folder,
        ordinal: usize,
        parents: crate::device::mutation::Parents,
    ) -> Result<i64> {
        self.write(move |db| Ok(db.query_row(
            "INSERT INTO filesystem_steps(run_id,ordinal,kind,folder_id,to_path_json,to_parents_json,state,attempted_at,parent_step_id)
             SELECT id,?2,'mkdir',?3,?4,?5,'intent',?6,
               (SELECT p.id FROM filesystem_steps p WHERE p.run_id=?1 AND p.kind='mkdir' AND p.state='done'
                  AND p.to_path_json=json_remove(?4,'$[#-1]')) FROM filesystem_runs WHERE id=?1 AND state='running' AND kind='apply'
             RETURNING id",
            params![run.to_string(),ordinal as i64,folder.id.to_string(),path(&folder.path),encode_proofs(&parents),now()],
            |row|row.get(0),
        )?)).await
    }

    pub(crate) async fn record_directory(
        &self,
        step: i64,
        state: &'static str,
        identity: Option<Vec<u8>>,
        reason: Option<&'static str>,
        recovered: bool,
    ) -> Result<()> {
        self.write(move |db| {
            let changed=db.execute(
                "UPDATE filesystem_steps SET state=?2,created_directory_key=?3,error_code=?4,settled_at=?5,
                  observed_at=?5,evidence_origin=?6,verification=CASE WHEN ?2='needsReview' THEN 'uncertain' ELSE 'verified' END
                 WHERE id=?1 AND kind='mkdir' AND state IN ('intent','needsReview') AND error_code IS NOT 'unexpectedMutation'",
                params![step,state,identity,reason,now(),if recovered {"recovered"}else{"live"}])?;
            if changed!=1 {return Err(Error::Unavailable);}
            Ok(())
        }).await
    }

    pub(crate) async fn pending_directories(
        &self,
        root: Vec<u8>,
    ) -> Result<Vec<(i64, String, crate::device::mutation::Parents)>> {
        self.read(move |db| {
            let mut query=db.prepare(
                "SELECT s.id,s.to_path_json,s.to_parents_json FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
                 JOIN workspaces w ON w.id=r.workspace_id WHERE w.root_key=?1 AND r.state='interrupted'
                   AND s.kind='mkdir' AND s.state IN ('intent','needsReview') AND s.error_code IS NOT 'unexpectedMutation'
                 ORDER BY r.authorized_at,s.ordinal LIMIT 128"
            )?;
            let mut rows=query.query([root])?;
            let mut pending=Vec::new();
            while let Some(row)=rows.next()? {
                pending.push((row.get(0)?,leaf(&row.get::<_,String>(1)?)?,proofs(&row.get::<_,String>(2)?)?));
            }
            Ok(pending)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{execution::contracts::Binding, persistence::tests::Directory};

    #[test]
    fn unresolved_paths_block_aliases_and_both_overlap_directions() {
        let pending = std::collections::BTreeSet::from([path_key("Projects/Reports/file.txt")]);
        assert!(overlaps(&pending, "PROJECTS/Reports"));
        assert!(overlaps(&pending, "Projects/Reports/File.txt"));
        assert!(overlaps(&pending, "Projects/Reports/file.txt/child"));
        assert!(!overlaps(&pending, "Projects/Reports/other.txt"));
        assert!(!overlaps(&pending, "Projects/Reports-old/file.txt"));
    }

    #[test]
    fn ten_thousand_queued_moves_and_an_atomic_intent_group() {
        tauri::async_runtime::block_on(async {
            let fixture = Directory::new();
            let store = Store::start(&fixture.0).unwrap();
            let plan = Uuid::new_v4();
            store.write(move |db| {
                db.execute_batch(
                    "INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at) VALUES ('w',X'AA','Fixture',1,1);
                     INSERT INTO discovery_runs(id,workspace_id,started_at,finished_at,status,examined,unavailable,file_count)
                        VALUES (1,'w',1,1,'complete',0,0,10000);
                     INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,finished_at)
                        VALUES ('proposal','w',1,'test','completed',1,'{}',1,1);
                     WITH RECURSIVE sequence(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM sequence WHERE n<10000)
                     INSERT INTO files(id,workspace_id,object_key,name_key,display_name,last_seen_at)
                        SELECT 'f'||n,'w',CAST(n AS BLOB),CAST(n||'.txt' AS BLOB),n||'.txt',1 FROM sequence;
                     INSERT INTO file_versions(id,file_id,revision,stat_stamp,preparation_suffix,source_sha256,observed_at)
                        SELECT 'v'||substr(id,2),id,1,X'01','txt',zeroblob(32),1 FROM files;"
                )?;
                let plan=plan.to_string();
                db.execute("INSERT INTO organization_plans(id,run_id,completeness,created_at) VALUES (?1,'proposal','complete',1)",[&plan])?;
                db.execute("INSERT INTO organization_validations VALUES ('validation',?1,0,1,1,zeroblob(32),'clear','{}')",[&plan])?;
                db.execute("UPDATE organization_plans SET approved_at=1,approval_sha256=zeroblob(32),approval_json='{}',validation_id='validation'
                    WHERE id=?1",[&plan])?;
                #[cfg(windows)]
                {
                    let mut query=db.prepare_cached("UPDATE files SET name_key=?2 WHERE id=?1")?;
                    for n in 1..=10_000 {
                        query.execute(params![format!("f{n}"),raw_name(&format!("{n}.txt"))])?;
                    }
                }
                Ok(())
            }).await.unwrap();
            let moves = (1..=10_000)
                .map(|n| Move {
                    file: format!("f{n}"),
                    version: format!("v{n}"),
                    object: n.to_string().into_bytes(),
                    stamp: vec![1],
                    digest: [0; 32],
                    from: format!("{n}.txt"),
                    to: format!("moved-{n}.txt"),
                    inverse: None,
                    from_parents: vec![],
                    to_parents: vec![],
                })
                .collect();
            let batch = Batch {
                plan: plan.to_string(),
                validation: "validation".into(),
                revision: 0,
                approval: vec![0; 32],
                apply: None,
                moves,
                folders: vec![],
            };
            let run = Uuid::new_v4();
            let request = Request {
                request_id: Uuid::new_v4(),
                binding: Binding {
                    scope_id: Uuid::new_v4(),
                    listing_generation: Uuid::new_v4(),
                },
                action: Action::Apply {
                    plan_id: plan,
                    edit_revision: 0,
                },
            };
            let ids = store
                .admit_execution(run, "w".into(), request, &batch, [0; 32])
                .await
                .unwrap();
            assert_eq!(ids.len(), 10_000);
            let group = ids[..16]
                .iter()
                .map(|id| (*id, vec![], vec![]))
                .collect::<Vec<_>>();
            let mut bad = group.clone();
            bad[15].0 = bad[0].0;
            assert!(store.arm_moves(bad).await.is_err());
            store.arm_moves(group).await.unwrap();
            let armed: i64 = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM filesystem_steps WHERE state='intent'",
                        [],
                        |r| r.get(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(armed, 16);

            // Seed the settled state directly to exercise the catalog writer at scale
            // without performing 10,000 physical file moves in a unit test.
            store
                .write(|db| {
                    db.execute_batch(
                        "UPDATE filesystem_steps SET state='done', verification='verified',
                        result_version_id=source_version_id, settled_at=2, evidence_origin='live';
                     INSERT INTO filesystem_file_heads(file_id,apply_step_id,expected_version_id)
                        SELECT file_id,id,source_version_id FROM filesystem_steps;
                     UPDATE filesystem_runs SET state='completed', finished_at=2;",
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let scan = |status, missing: bool| super::super::catalog::Scan {
                root_key: vec![0xaa],
                label: "Fixture".into(),
                started_at: 3,
                examined: 10_000,
                unavailable: 0,
                status,
                files: (1..=10_000)
                    .filter(|&n| !missing || n != 1)
                    .map(|n| {
                        let name = format!("{n}.txt");
                        super::super::catalog::Observation {
                            object_key: n.to_string().into_bytes(),
                            name_key: raw_name(&name),
                            display_name: name,
                            extension: Some("txt".into()),
                            size: None,
                            stamp: vec![1],
                            preparation_suffix: "txt".into(),
                            parents: vec![],
                            parent_proofs: vec![],
                            exact_leaf: None,
                        }
                    })
                    .collect(),
                missing_tracked: vec![],
            };
            let started = std::time::Instant::now();
            store.reconcile(scan("complete", false)).await.unwrap();
            eprintln!(
                "10,000-head catalog reconciliation: {:?}",
                started.elapsed()
            );
            let changed = || {
                store.read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM filesystem_steps WHERE verification='changed'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
            };
            assert_eq!(changed().await.unwrap(), 0);
            store.reconcile(scan("partial", true)).await.unwrap();
            assert_eq!(changed().await.unwrap(), 0);
            store.reconcile(scan("complete", true)).await.unwrap();
            assert_eq!(changed().await.unwrap(), 1);
        });
    }
}
