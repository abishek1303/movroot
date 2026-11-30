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
        self.search_history(query, before, String::new()).await
    }

    pub(crate) async fn search_history(
        &self,
        query: HistoryQuery,
        before: Option<i64>,
        search: String,
    ) -> Result<HistoryPage> {
        self.read(move |db| {
            // The renderer supplies filters and a cursor. Query text and page size stay native.
            let (sql, filter) = match query {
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
                statement.query(params![filter,before,PAGE_SIZE as i64+1])?
            } else {
                statement.query(params![filter,before,PAGE_SIZE as i64+1,search])?
            };
            let mut values = Vec::new();
            let mut next = None;
            while let Some(row) = cursor.next()? {
                let id: i64 = row.get(0)?;
                let row: String = row.get(1)?;
                if values.len() == PAGE_SIZE {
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
          AND EXISTS (SELECT 1 FROM analysis_results a WHERE a.file_version_id = v.id AND a.state = 'published'))
)
FROM workspaces w WHERE ?1 = '' AND w.last_scan_at IS NOT NULL
    AND w.rowid <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY w.rowid DESC LIMIT ?3";

const SCANS: &str = "
SELECT s.id, json_object(
    'id', s.id, 'startedAt', s.started_at, 'at', s.finished_at, 'status', s.status,
    'files', s.file_count, 'examined', s.examined, 'unavailable', s.unavailable,
    'analyzed', (SELECT count(*) FROM discovery_run_files m WHERE m.scan_id = s.id AND EXISTS (
        SELECT 1 FROM analysis_results a WHERE a.file_version_id = m.file_version_id AND a.state = 'published'))
)
FROM discovery_runs s WHERE s.workspace_id = ?1 AND s.id <= coalesce(?2 - 1, 9223372036854775807)
ORDER BY s.id DESC LIMIT ?3";

const RUNS: &str = "
SELECT r.rowid, json_object(
    'id', r.id, 'startedAt', r.started_at, 'at', r.finished_at, 'status', r.state,
    'model', p.model_key, 'parentRunId', r.parent_run_id, 'stopReason', r.stop_reason,
    'files', (SELECT count(*) FROM analysis_run_items i WHERE i.run_id = r.id),
    'analyzed', (SELECT count(*) FROM analysis_run_items i WHERE i.run_id = r.id AND i.state = 'succeeded'),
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
                "SELECT coalesce(i.display_name, f.display_name), f.object_key, v.stat_stamp, v.source_sha256, i.representation
                 FROM analysis_run_items i JOIN analysis_runs r ON r.id = i.run_id
                 JOIN file_versions v ON v.id = i.file_version_id JOIN files f ON f.id = v.file_id
                 JOIN analysis_profiles p ON p.id = r.profile_id
                 WHERE r.id = ?1 AND r.workspace_id = ?2 AND r.state <> 'running'
                   AND p.provider_key = ?3 AND p.model_key = ?4 AND p.semantic_schema = ?5 AND p.pipeline_revision = ?6
                 ORDER BY i.ordinal LIMIT 10000",
            )?;
            use crate::inference::file;
            let rows = query.query_map(params![parent.to_string(), workspace, file::PROVIDER,
                file::CONFIG.model, file::CONFIG.name, file::CONFIG.pipeline_revision], |row| {
                Ok(ContinuationMember { name: row.get(0)?, object: row.get(1)?, stamp: row.get(2)?,
                    digest: row.get(3)?, representation: row.get(4)? })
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
