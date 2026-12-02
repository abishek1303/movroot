use super::{Result, Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

const PAGE_SIZE: usize = 25;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum HistoryQuery {
    Workspaces,
    OrganizationSessions,
    OrganizationSnapshot { run_id: Uuid },
    Scans { workspace_id: Uuid },
    Runs { workspace_id: Uuid },
    ScanFiles { scan_id: i64 },
    RunFiles { run_id: Uuid },
    OrganizationRuns { workspace_id: Uuid },
    OrganizationFiles { plan_id: Uuid },
    FilesystemRuns { workspace_id: Uuid },
    FilesystemSteps { run_id: Uuid },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryPage {
    rows: Vec<Value>,
    next: Option<i64>,
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn history(
        &self,
        query: HistoryQuery,
        before: Option<i64>,
    ) -> Result<HistoryPage> {
        self.search_history(query, before, String::new(), None)
            .await
    }

    pub(crate) async fn search_history(
        &self,
        query: HistoryQuery,
        before: Option<i64>,
        search: String,
        page_size: Option<usize>,
    ) -> Result<HistoryPage> {
        self.read(move |db| {
            // SQL stays native. The command admits only supported session page sizes.
            let page_size = if matches!(&query, HistoryQuery::OrganizationSnapshot { .. }) { 256 } else { page_size.unwrap_or(PAGE_SIZE) };
            let (sql, filter) = match query {
                HistoryQuery::OrganizationSessions => (ORGANIZATION_SESSIONS, String::new()),
                HistoryQuery::OrganizationSnapshot { run_id } => (ORGANIZATION_SNAPSHOT, run_id.to_string()),
                HistoryQuery::Workspaces => (WORKSPACES, String::new()),
                HistoryQuery::Scans { workspace_id } => (SCANS, workspace_id.to_string()),
                HistoryQuery::Runs { workspace_id } => (RUNS, workspace_id.to_string()),
                HistoryQuery::ScanFiles { scan_id } => (SCAN_FILES, scan_id.to_string()),
                HistoryQuery::RunFiles { run_id } => (RUN_FILES, run_id.to_string()),
                HistoryQuery::OrganizationRuns { workspace_id } => {
                    (ORGANIZATION_RUNS, workspace_id.to_string())
                }
                HistoryQuery::FilesystemRuns { workspace_id } => {
                    (FILESYSTEM_RUNS, workspace_id.to_string())
                }
                HistoryQuery::FilesystemSteps { run_id } => (FILESYSTEM_STEPS, run_id.to_string()),
                HistoryQuery::OrganizationFiles { plan_id } => {
                    (ORGANIZATION_FILES, plan_id.to_string())
                }
            };
            let filtered;
            let statement_sql = if search.is_empty() { sql } else {
                let (base, order) = sql.rsplit_once("ORDER BY").ok_or(super::Error::Unavailable)?;
                if !order.ends_with("LIMIT ?3") { return Err(super::Error::Unavailable); }
                filtered = format!("WITH scoped(id, row) AS ({base}) SELECT id,row FROM scoped
                    WHERE EXISTS (SELECT 1 FROM json_each(scoped.row) AS field
                        WHERE field.key IN ('name','summary','kind','status','from','to','destination','decision')
                        AND instr(lower(CAST(field.value AS TEXT)),lower(?4))>0)
                    ORDER BY id DESC LIMIT ?3");
                &filtered
            };
            let mut statement = db.prepare_cached(statement_sql)?;
            let mut cursor = if search.is_empty() {
                statement.query(params![filter,before,page_size as i64+1])?
            } else {
                statement.query(params![filter,before,page_size as i64+1,search])?
            };
            let mut values = Vec::new();
            let mut next = None;
            while let Some(row) = cursor.next()? {
                let id: i64 = row.get(0)?;
                let row: String = row.get(1)?;
                if values.len() == page_size {
                    return Ok(HistoryPage { rows: values, next });
                }
                values.push(serde_json::from_str(&row).map_err(|_| super::Error::Unavailable)?);
                next = Some(id);
            }
            Ok(HistoryPage {
                rows: values,
                next: None,
            })
        })
        .await
    }
}

const WORKSPACES: &str = "
SELECT w.rowid, json_object(
    'id', w.id, 'name', w.label, 'at', w.last_scan_at,
    'status', w.last_scan_status,
    'files', (SELECT count(*) FROM files f WHERE f.workspace_id = w.id AND f.removed_at IS NULL),
    'analyzed', (SELECT count(*) FROM files f JOIN file_versions v ON v.file_id = f.id
        WHERE f.workspace_id = w.id AND f.removed_at IS NULL AND v.superseded_at IS NULL
          AND EXISTS (SELECT 1 FROM analysis_results a WHERE a.file_version_id = v.id AND a.state = 'published' AND a.representation <> 'metadata'))
)
FROM workspaces w WHERE ?1 = '' AND w.last_scan_at IS NOT NULL
    AND w.rowid <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY w.rowid DESC LIMIT ?3";

const SCANS: &str = "
SELECT s.id, json_object(
    'id', s.id, 'startedAt', s.started_at, 'at', s.finished_at, 'status', s.status,
    'files', s.file_count, 'examined', s.examined, 'unavailable', s.unavailable,
    'analyzed', (SELECT count(*) FROM discovery_run_files m WHERE m.scan_id = s.id AND EXISTS (
        SELECT 1 FROM analysis_results a WHERE a.file_version_id = m.file_version_id AND a.state = 'published' AND a.representation <> 'metadata'))
)
FROM discovery_runs s WHERE s.workspace_id = ?1 AND s.id <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY s.id DESC LIMIT ?3";

const RUNS: &str = "
SELECT r.rowid, json_object(
    'id', r.id, 'startedAt', r.started_at, 'at', r.finished_at, 'status', r.state,
    'model', p.model_key, 'parentRunId', r.parent_run_id, 'stopReason', r.stop_reason,
    'files', (SELECT count(*) FROM analysis_run_items i WHERE i.run_id = r.id),
    'analyzed', (SELECT count(*) FROM analysis_run_items i WHERE i.run_id = r.id AND i.state = 'succeeded' AND i.representation <> 'metadata'),
    'cost', (SELECT sum(a.estimated_nanos) FROM inference_attempts a JOIN analysis_run_items i
        ON i.id = a.run_item_id WHERE i.run_id = r.id),
    'reserve', (SELECT sum(a.reserve_nanos) FROM inference_attempts a JOIN analysis_run_items i
        ON i.id = a.run_item_id WHERE i.run_id = r.id AND a.accounting_state = 'outstanding'),
    'upperEstimate', (SELECT max(a.upper_estimate) FROM inference_attempts a JOIN analysis_run_items i
        ON i.id = a.run_item_id WHERE i.run_id = r.id)
)
FROM analysis_runs r JOIN analysis_profiles p ON p.id = r.profile_id
WHERE r.workspace_id = ?1 AND r.rowid <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY r.rowid DESC LIMIT ?3";

const SCAN_FILES: &str = "
SELECT m.id, json_object(
    'id', m.id, 'name', m.display_name, 'revision', v.revision, 'size', m.size_bytes,
    'summary', (SELECT substr(json_extract(a.semantic_json, '$.summary'), 1, 512)
       FROM analysis_results a WHERE a.file_version_id = v.id AND a.state = 'published'
       ORDER BY a.published_at DESC, a.id DESC LIMIT 1)
)
FROM discovery_run_files m JOIN file_versions v ON v.id = m.file_version_id
WHERE m.scan_id = cast(?1 AS INTEGER) AND m.id <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY m.id DESC LIMIT ?3";

const RUN_FILES: &str = "
SELECT i.rowid, json_object(
    'id', i.rowid, 'name', coalesce(i.display_name, f.display_name),
    'historicalName', CASE WHEN i.display_name IS NULL THEN 0 ELSE 1 END,
    'revision', v.revision, 'status', i.state, 'failure', i.failure_code,
    'completionSource', i.completion_source,
    'summary', (SELECT substr(json_extract(a.semantic_json, '$.summary'), 1, 512)
       FROM analysis_results a JOIN inference_attempts t ON t.id = a.source_attempt_id
       WHERE (t.run_item_id = i.id OR a.id = i.reused_result_id) AND a.state = 'published'
       ORDER BY t.attempt_no DESC LIMIT 1),
    'cost', (SELECT sum(t.estimated_nanos) FROM inference_attempts t WHERE t.run_item_id = i.id),
    'reserve', (SELECT sum(t.reserve_nanos) FROM inference_attempts t WHERE t.run_item_id = i.id
        AND t.accounting_state = 'outstanding'),
    'upperEstimate', (SELECT max(t.upper_estimate) FROM inference_attempts t WHERE t.run_item_id = i.id)
)
FROM analysis_run_items i JOIN file_versions v ON v.id = i.file_version_id JOIN files f ON f.id = v.file_id
WHERE i.run_id = ?1 AND i.rowid <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY i.rowid DESC LIMIT ?3";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContinuationMember {
    pub not_prepared: bool,
    pub name: String,
    #[serde(skip)]
    pub object: Vec<u8>,
    #[serde(skip)]
    pub stamp: Vec<u8>,
    #[serde(skip)]
    pub digest: Option<Vec<u8>>,
    #[serde(skip)]
    pub representation: String,
}

impl Store {
    pub(crate) async fn continuation(
        &self,
        parent: Uuid,
        workspace: String,
    ) -> Result<Vec<ContinuationMember>> {
        self.read(move |db| {
            let mut query = db.prepare(
                "SELECT coalesce(i.display_name, f.display_name), f.object_key, v.stat_stamp, v.source_sha256, i.representation, coalesce(i.failure_code='notPrepared',0)
                 FROM analysis_run_items i JOIN analysis_runs r ON r.id = i.run_id
                 JOIN file_versions v ON v.id = i.file_version_id JOIN files f ON f.id = v.file_id
                 JOIN analysis_profiles p ON p.id = r.profile_id
                 WHERE r.id = ?1 AND r.workspace_id = ?2 AND r.state <> 'running'
                   AND p.provider_key = ?3 AND p.model_key = ?4 AND p.semantic_schema = ?5 AND p.pipeline_revision <= ?6
                 ORDER BY i.ordinal",
            )?;
            use crate::inference::file;
            let rows = query.query_map(params![parent.to_string(), workspace, file::PROVIDER,
                file::CONFIG.model, file::CONFIG.name, file::CONFIG.pipeline_revision], |row| {
                Ok(ContinuationMember { name: row.get(0)?, object: row.get(1)?, stamp: row.get(2)?,
                    digest: row.get(3)?, representation: row.get(4)?, not_prepared: row.get(5)? })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }
}

const ORGANIZATION_RUNS: &str = "
SELECT r.rowid,json_object(
  'id',r.id,'status',r.state,'at',r.started_at,'plan',p.id,'approved',p.approved_at,
  'stopReason',r.stop_reason,'files',(SELECT count(*) FROM organization_members m WHERE m.run_id=r.id),
  'cost',(SELECT sum(a.estimated_nanos) FROM inference_attempts a JOIN organization_steps s ON s.id=a.organization_step_id WHERE s.run_id=r.id),
  'reserve',(SELECT sum(a.reserve_nanos) FROM inference_attempts a JOIN organization_steps s ON s.id=a.organization_step_id
     WHERE s.run_id=r.id AND a.accounting_state='outstanding'),
  'upperEstimate',(SELECT max(a.upper_estimate) FROM inference_attempts a JOIN organization_steps s ON s.id=a.organization_step_id WHERE s.run_id=r.id))
FROM organization_runs r LEFT JOIN organization_plans p ON p.run_id=r.id
WHERE r.workspace_id=?1 AND r.rowid<coalesce(?2,9223372036854775807)
ORDER BY r.rowid DESC LIMIT ?3";

const ORGANIZATION_FILES: &str = "
SELECT i.rowid,json_object('id',i.rowid,'name',m.display_name,'status',i.disposition,'decision',i.decision,
  'destination',(SELECT f.segment FROM organization_folders f WHERE f.plan_id=i.plan_id AND
     f.id=CASE WHEN i.destination_edited=1 THEN i.edited_folder_id ELSE i.target_folder_id END),
  'stem', CASE WHEN i.use_stem=1 THEN i.edited_stem ELSE NULL END)
FROM organization_items i JOIN organization_members m ON m.run_id=i.run_id AND m.ordinal=i.member_ordinal
WHERE i.plan_id=?1 AND i.rowid<coalesce(?2,9223372036854775807)
ORDER BY i.rowid DESC LIMIT ?3";

const FILESYSTEM_RUNS: &str = "
SELECT r.rowid, json_object(
    'id', r.id, 'plan', r.plan_id, 'at', r.authorized_at, 'kind', r.kind, 'status', r.state,
    'completed', (SELECT count(*) FROM filesystem_steps s WHERE s.run_id=r.id AND s.kind='move' AND s.state='done'),
    'directoriesCreated',(SELECT count(*) FROM filesystem_steps s WHERE s.run_id=r.id AND s.kind='mkdir' AND s.state='done'),
    'needsReview', (SELECT count(*) FROM filesystem_steps s WHERE s.run_id=r.id AND s.state IN ('intent','needsReview')),
    'closedUnresolved', (SELECT count(*) FROM filesystem_steps s WHERE s.run_id=r.id AND s.state='closedUnresolved'),
    'undoEligible', (SELECT count(*) FROM filesystem_file_heads h JOIN filesystem_steps s ON s.id=h.apply_step_id
        JOIN file_versions v ON v.id=h.expected_version_id AND v.superseded_at IS NULL WHERE s.run_id=r.id),
    'reversed', (SELECT count(*) FROM filesystem_steps s JOIN filesystem_steps i ON i.inverse_of_step_id=s.id
        WHERE s.run_id=r.id AND i.state='done')
)
FROM filesystem_runs r WHERE r.workspace_id=?1 AND r.rowid < coalesce(?2,9223372036854775807)
ORDER BY r.rowid DESC LIMIT ?3";

const FILESYSTEM_STEPS: &str = "
SELECT s.id, json_object(
    'id',s.id,'from',(SELECT group_concat(value, '/') FROM json_each(s.from_path_json)),
    'to',(SELECT group_concat(value, '/') FROM json_each(s.to_path_json)),'status',s.state,
    'reason',s.error_code,'verification',s.verification,'evidenceOrigin',s.evidence_origin
)
FROM filesystem_steps s WHERE s.run_id=?1 AND s.id < coalesce(?2,9223372036854775807)
ORDER BY s.id DESC LIMIT ?3";

const ORGANIZATION_SESSIONS: &str = "
SELECT r.rowid, json_object(
  'id',r.id,'workspaceId',w.id,'name',w.label,'at',coalesce(a.authorized_at,r.started_at),
  'status', CASE WHEN a.id IS NOT NULL THEN a.state WHEN r.state='completed' AND d.status='complete' AND EXISTS(SELECT 1 FROM organization_items i WHERE i.plan_id=p.id AND i.disposition IN ('keep','inherited'))
       AND NOT EXISTS(SELECT 1 FROM organization_items i WHERE i.plan_id=p.id AND i.disposition NOT IN ('keep','inherited','held')) THEN 'noChanges' WHEN r.state='completed' THEN 'proposed' ELSE r.state END,
  'plan',p.id,'applyRun',a.id,'applyAt',a.finished_at,'stopReason',coalesce(a.stop_reason,r.stop_reason),
  'files',(SELECT count(*) FROM organization_members m WHERE m.run_id=r.id),
  'cost',(SELECT sum(ia.estimated_nanos) FROM inference_attempts ia JOIN organization_steps s
     ON s.id=ia.organization_step_id WHERE s.run_id=r.id AND ia.accounting_state<>'outstanding'),
  'upperEstimate',(SELECT max(ia.upper_estimate) FROM inference_attempts ia JOIN organization_steps s
     ON s.id=ia.organization_step_id WHERE s.run_id=r.id AND ia.estimated_nanos IS NOT NULL AND ia.accounting_state<>'outstanding'),
  'undoEligible',EXISTS(SELECT 1 FROM filesystem_steps s JOIN filesystem_file_heads h ON h.apply_step_id=s.id
     JOIN file_versions v ON v.id=h.expected_version_id AND v.superseded_at IS NULL WHERE s.run_id=a.id),
  'needsReview',EXISTS(SELECT 1 FROM filesystem_steps s WHERE s.run_id=a.id AND s.state IN ('intent','needsReview')),
  'recoveryRun',(SELECT u.id FROM filesystem_runs u WHERE u.apply_run_id=a.id AND EXISTS(
     SELECT 1 FROM filesystem_steps s WHERE s.run_id=u.id AND s.state IN ('intent','needsReview')) ORDER BY u.rowid DESC LIMIT 1),
  'canContinue',a.id IS NULL AND r.state IN ('failed','partial','interrupted','cancelled'))
FROM organization_runs r JOIN workspaces w ON w.id=r.workspace_id
LEFT JOIN discovery_runs d ON d.id=r.scan_id
LEFT JOIN organization_plans p ON p.run_id=r.id
LEFT JOIN filesystem_runs a ON a.plan_id=p.id AND a.kind='apply'
WHERE ?1='' AND r.rowid < coalesce(?2,9223372036854775807)
ORDER BY r.rowid DESC LIMIT ?3";

// Use only recorded paths. A destination appears in After only when the journal verified it.
const ORGANIZATION_SNAPSHOT: &str = "
SELECT id,row FROM (
  SELECT m.ordinal+1 AS id, json_object('id',m.ordinal+1,'folder',json('false'),
    'before',json(coalesce(s.from_path_json,m.location_json)),
    'after',json(CASE
      WHEN a.id IS NULL AND d.status='complete' AND EXISTS(SELECT 1 FROM organization_items i WHERE i.plan_id=p.id AND i.disposition IN ('keep','inherited'))
       AND NOT EXISTS(SELECT 1 FROM organization_items i WHERE i.plan_id=p.id AND i.disposition NOT IN ('keep','inherited','held')) THEN m.location_json
      WHEN a.finished_at IS NULL THEN NULL
      WHEN s.id IS NULL OR s.state='queued' THEN m.location_json
      WHEN s.state='done' AND (s.verification='verified' OR (s.settled_at IS NOT NULL AND s.evidence_origin IS NOT NULL)) THEN s.to_path_json
    END),'verification',s.verification) AS row
  FROM organization_members m
  LEFT JOIN organization_runs r ON r.id=m.run_id
  LEFT JOIN discovery_runs d ON d.id=r.scan_id
  LEFT JOIN organization_plans p ON p.run_id=m.run_id
  LEFT JOIN filesystem_runs a ON a.plan_id=p.id AND a.kind='apply'
  LEFT JOIN filesystem_steps s ON s.run_id=a.id AND s.file_id=m.file_id
  WHERE m.run_id=?1
  UNION ALL
  SELECT s.ordinal+10001 AS id, json_object('id',s.ordinal+10001,'folder',json('true'),
    'before',NULL,'after',json(s.to_path_json),'verification',s.verification) AS row
  FROM filesystem_steps s JOIN filesystem_runs a ON s.run_id=a.id
  JOIN organization_plans p ON p.id=a.plan_id
  WHERE p.run_id=?1 AND a.kind='apply' AND a.finished_at IS NOT NULL
    AND s.kind='mkdir' AND s.state='done' AND (s.verification='verified' OR (s.settled_at IS NOT NULL AND s.evidence_origin IS NOT NULL))
) WHERE id < coalesce(?2,9223372036854775807)
ORDER BY id DESC LIMIT ?3";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organization_history_distinguishes_a_partial_apply_from_its_proposal() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            r#"
            CREATE TABLE workspaces(id,label);
            CREATE TABLE organization_runs(id,workspace_id,started_at,state,stop_reason,scan_id);
            CREATE TABLE discovery_runs(id,status);
            INSERT INTO discovery_runs VALUES (1,'complete');
            CREATE TABLE organization_plans(id,run_id);
            CREATE TABLE organization_members(run_id,ordinal,file_id,location_json);
            CREATE TABLE organization_items(plan_id,disposition);
            CREATE TABLE organization_steps(id,run_id);
            CREATE TABLE inference_attempts(organization_step_id,estimated_nanos,accounting_state,upper_estimate);
            CREATE TABLE filesystem_runs(id,plan_id,apply_run_id,kind,state,authorized_at,finished_at,stop_reason);
            CREATE TABLE filesystem_steps(id,run_id,ordinal,file_id,from_path_json,to_path_json,kind,state,verification,settled_at,evidence_origin);
            CREATE TABLE filesystem_file_heads(apply_step_id,expected_version_id);
            CREATE TABLE file_versions(id,superseded_at);
            INSERT INTO workspaces VALUES ('workspace','Synthetic workspace');
            INSERT INTO organization_runs VALUES ('applied','workspace',1,'completed',NULL,1), ('draft','workspace',2,'completed',NULL,1), ('keep-run','workspace',0,'completed',NULL,1);
            INSERT INTO organization_plans VALUES ('plan','applied'), ('draft-plan','draft'), ('keep-plan','keep-run');
            INSERT INTO organization_items VALUES ('keep-plan','keep');
            INSERT INTO organization_members VALUES
              ('applied',0,'moved','["Old","receipt.txt"]'),
              ('applied',1,'uncertain','["notes.txt"]'),
              ('applied',2,'untouched','["reference.txt"]');
            INSERT INTO organization_members VALUES ('keep-run',0,'kept','["kept.txt"]');
            INSERT INTO filesystem_runs VALUES ('apply','plan',NULL,'apply','partial',3,4,NULL);
            INSERT INTO filesystem_steps VALUES
              (10,'apply',0,NULL,NULL,'["Receipts"]','mkdir','done','changed',4,'live'),
              (11,'apply',1,'moved','["Old","receipt.txt"]','["Receipts","receipt.txt"]','move','done','changed',4,'live'),
              (12,'apply',2,'uncertain','["notes.txt"]','["Receipts","notes.txt"]','move','needsReview','uncertain',4,'live');
            INSERT INTO organization_steps VALUES ('step','applied');
            INSERT INTO inference_attempts VALUES ('step',230,'reconciled',0), ('step',NULL,'outstanding',1);
            "#,
        ).unwrap();
        let read = |sql, filter| {
            db.prepare(sql)
                .unwrap()
                .query_map(params![filter, None::<i64>, 26], |row| {
                    let json: String = row.get(1)?;
                    Ok(serde_json::from_str::<Value>(&json).unwrap())
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let sessions = read(ORGANIZATION_SESSIONS, "");
        assert_eq!(sessions[0]["status"], "noChanges");
        assert_eq!(sessions[2]["status"], "partial");
        assert_eq!(sessions[1]["status"], "proposed");
        let unchanged = read(ORGANIZATION_SNAPSHOT, "keep-run");
        assert_eq!(unchanged[0]["before"], unchanged[0]["after"]);
        assert_eq!(sessions[2]["cost"], 230);
        assert_eq!(sessions[2]["needsReview"], 1);
        let snapshot = read(ORGANIZATION_SNAPSHOT, "applied");
        assert_eq!(snapshot[0]["after"], serde_json::json!(["Receipts"]));
        assert_eq!(snapshot[1]["after"], serde_json::json!(["reference.txt"]));
        assert_eq!(snapshot[2]["before"], serde_json::json!(["notes.txt"]));
        assert!(snapshot[2]["after"].is_null());
        assert_eq!(
            snapshot[3]["before"],
            serde_json::json!(["Old", "receipt.txt"])
        );
        assert_eq!(
            snapshot[3]["after"],
            serde_json::json!(["Receipts", "receipt.txt"])
        );
    }
}
