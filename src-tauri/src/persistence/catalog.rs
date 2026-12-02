use super::{Result, Store, now};
use rusqlite::{OptionalExtension, params};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

pub(crate) struct Observation {
    pub object_key: Vec<u8>,
    pub name_key: Vec<u8>,
    pub display_name: String,
    pub extension: Option<String>,
    pub size: Option<i64>,
    pub stamp: Vec<u8>,
    pub preparation_suffix: String,
    pub parents: Vec<String>,
    pub parent_proofs: crate::device::mutation::Parents,
    pub exact_leaf: Option<String>,
}

pub(crate) struct Scan {
    pub root_key: Vec<u8>,
    pub label: String,
    pub started_at: i64,
    pub examined: usize,
    pub unavailable: usize,
    pub status: &'static str,
    pub files: Vec<Observation>,
    pub missing_tracked: Vec<Vec<u8>>,
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn reconcile(&self, scan: Scan) -> Result<String> {
        self.reconcile_bound(scan, Arc::new(AtomicBool::new(false)))
            .await
            .map(|(workspace, _)| workspace)
    }

    pub(crate) async fn reconcile_bound(
        &self,
        scan: Scan,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(String, i64)> {
        self.write(move |transaction| {
            reconcile_live(transaction, scan, || !cancelled.load(Ordering::Acquire))
        })
        .await
    }
}

fn reconcile_live(
    transaction: &rusqlite::Transaction<'_>,
    scan: Scan,
    live: impl Fn() -> bool,
) -> Result<(String, i64)> {
    if !live() {
        return Err(super::Error::Unavailable);
    }
    let result = reconcile(transaction, scan, &live)?;
    if !live() {
        return Err(super::Error::Unavailable);
    }
    Ok(result)
}

const CHANGED_HEADS_SQL: &str = "UPDATE filesystem_steps AS step SET verification='changed'
         WHERE step.verification='verified' AND EXISTS (
            SELECT 1 FROM filesystem_file_heads h JOIN files f ON f.id=h.file_id
            JOIN file_versions v ON v.id=h.expected_version_id
            JOIN scan_entries s ON s.object_key=f.object_key
            WHERE h.apply_step_id=step.id AND f.workspace_id=?1
              AND (v.stat_stamp<>s.stat_stamp OR f.name_key<>s.name_key OR f.parent_key<>s.parent_key))";

const MISSING_HEADS_SQL: &str = "UPDATE filesystem_steps AS step SET verification='changed'
         WHERE step.verification IN ('verified','uncertain') AND EXISTS (
            SELECT 1 FROM filesystem_file_heads h JOIN files f ON f.id=h.file_id
            WHERE h.apply_step_id=step.id AND f.workspace_id=?1 AND (
              (?2 AND f.parent_key=X'') OR EXISTS (
                SELECT 1 FROM missing_tracked_objects t WHERE t.object_key=f.object_key))
              AND NOT EXISTS(SELECT 1 FROM scan_entries s WHERE s.object_key=f.object_key)
         )";

fn reconcile(
    transaction: &rusqlite::Transaction<'_>,
    scan: Scan,
    live: &impl Fn() -> bool,
) -> Result<(String, i64)> {
    let observed = now();
    let workspace: String = transaction.query_row(
        "INSERT INTO workspaces(id, root_key, label, created_at, last_opened_at, last_scan_at, last_scan_status)
         VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?5)
         ON CONFLICT(root_key) DO UPDATE SET label = excluded.label,
             last_opened_at = excluded.last_opened_at, last_scan_at = excluded.last_scan_at,
             last_scan_status = excluded.last_scan_status
         RETURNING id",
        params![Uuid::new_v4().to_string(), scan.root_key, scan.label, observed, scan.status],
        |row| row.get(0),
    )?;
    transaction.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS scan_entries(
            object_key BLOB NOT NULL, name_key BLOB NOT NULL, display_name TEXT NOT NULL,
            extension TEXT, size_bytes INTEGER, stat_stamp BLOB NOT NULL, preparation_suffix TEXT NOT NULL,
            proposed_id TEXT NOT NULL, proposed_version TEXT NOT NULL,
            parent_key BLOB NOT NULL, parent_path TEXT NOT NULL, parent_proofs TEXT NOT NULL, location TEXT
         ) STRICT;
         CREATE INDEX IF NOT EXISTS scan_entries_object ON scan_entries(object_key);
         CREATE INDEX IF NOT EXISTS scan_entries_name ON scan_entries(parent_key,name_key);
         CREATE TEMP TABLE IF NOT EXISTS missing_tracked_objects(object_key BLOB PRIMARY KEY) STRICT;
         DELETE FROM missing_tracked_objects;
         DELETE FROM scan_entries;",
    )?;
    {
        let mut insert = transaction
            .prepare("INSERT INTO scan_entries VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)")?;
        for (index, file) in scan.files.into_iter().enumerate() {
            if index % 256 == 0 && !live() {
                return Err(super::Error::Unavailable);
            }
            let location = file.exact_leaf.as_ref().map(|leaf| {
                let mut parts = file.parents.clone();
                parts.push(leaf.clone());
                serde_json::json!(parts).to_string()
            });
            insert.execute(params![
                file.object_key,
                file.name_key,
                file.display_name,
                file.extension,
                file.size,
                file.stamp,
                file.preparation_suffix,
                Uuid::new_v4().to_string(),
                Uuid::new_v4().to_string(),
                file.parent_proofs.last().cloned().unwrap_or_default(),
                serde_json::json!(file.parents).to_string(),
                serde_json::json!(file.parent_proofs).to_string(),
                location
            ])?;
        }
    }
    transaction.execute(
        "DELETE FROM scan_entries WHERE object_key IN (
            SELECT s.source_object_key FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
            WHERE r.workspace_id=?1 AND s.state IN ('intent','needsReview'))",
        [&workspace],
    )?;
    {
        let mut insert = transaction
            .prepare_cached("INSERT OR IGNORE INTO missing_tracked_objects VALUES (?1)")?;
        for (index, object) in scan.missing_tracked.into_iter().enumerate() {
            if index % 256 == 0 && !live() {
                return Err(super::Error::Unavailable);
            }
            insert.execute([object])?;
        }
    }
    // Treat an ambiguous listing like an incomplete scan. Its unambiguous entries
    // can still establish positive observations, and unseen entries stay live.
    let complete = scan.status == "complete"
        && transaction.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM scan_entries GROUP BY object_key HAVING count(*) > 1)
                 AND NOT EXISTS(SELECT 1 FROM scan_entries GROUP BY parent_key,name_key HAVING count(*) > 1)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
    transaction.execute(
        "DELETE FROM scan_entries WHERE object_key IN (
            SELECT object_key FROM scan_entries GROUP BY object_key HAVING count(*) > 1
         ) OR (parent_key,name_key) IN (
            SELECT parent_key,name_key FROM scan_entries GROUP BY parent_key,name_key HAVING count(*) > 1
         )",
        [],
    )?;
    // A changed native leaf invalidates an M5 undo head even when the OS
    // timestamp is unchanged. Ordinary discovery keeps its existing rules.
    transaction.execute(
        "UPDATE file_versions AS v SET superseded_at=?2
         WHERE v.superseded_at IS NULL AND EXISTS (
            SELECT 1 FROM files f JOIN scan_entries s ON s.object_key=f.object_key
            JOIN filesystem_file_heads h ON h.file_id=f.id AND h.expected_version_id=v.id
            WHERE f.id=v.file_id AND f.workspace_id=?1 AND (f.name_key<>s.name_key OR f.parent_key<>s.parent_key))",
        params![workspace, observed],
    )?;
    transaction.execute(CHANGED_HEADS_SQL, [&workspace])?;
    transaction.execute(MISSING_HEADS_SQL, params![workspace, complete])?;
    // Free occupied names before upserts so swapping two names is atomic.
    if !live() {
        return Err(super::Error::Unavailable);
    }
    transaction.execute(
        "UPDATE files SET removed_at = ?2
         WHERE workspace_id = ?1 AND removed_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
               WHERE r.workspace_id=?1 AND s.file_id=files.id AND s.state IN ('intent','needsReview'))
           AND (
           EXISTS (SELECT 1 FROM scan_entries s WHERE s.parent_key=files.parent_key AND s.name_key=files.name_key AND s.object_key<>files.object_key)
           OR EXISTS (SELECT 1 FROM scan_entries s WHERE s.object_key=files.object_key AND (s.name_key<>files.name_key OR s.parent_key<>files.parent_key))
           OR ((?3 AND files.parent_key=X'' OR EXISTS(SELECT 1 FROM missing_tracked_objects t WHERE t.object_key=files.object_key))
               AND NOT EXISTS (SELECT 1 FROM scan_entries s WHERE s.object_key=files.object_key))
         )",
        params![workspace, observed, complete],
    )?;
    if !live() {
        return Err(super::Error::Unavailable);
    }
    transaction.execute(
        "INSERT INTO files(id, workspace_id, object_key, name_key, display_name, extension, size_bytes, last_seen_at, parent_key,parent_path_json,parent_proofs_json)
         SELECT proposed_id, ?1, object_key, name_key, display_name, extension, size_bytes, ?2,parent_key,parent_path,parent_proofs
         FROM scan_entries WHERE true
         ON CONFLICT(workspace_id, object_key) DO UPDATE SET name_key = excluded.name_key,
           display_name = excluded.display_name, extension = excluded.extension,
           size_bytes = excluded.size_bytes, last_seen_at = excluded.last_seen_at, removed_at = NULL,
           parent_key=excluded.parent_key,parent_path_json=excluded.parent_path_json,parent_proofs_json=excluded.parent_proofs_json",
        params![workspace, observed],
    )?;
    if !live() {
        return Err(super::Error::Unavailable);
    }
    transaction.execute(
        "UPDATE file_versions AS v SET superseded_at = ?2
         WHERE v.superseded_at IS NULL AND EXISTS (
           SELECT 1 FROM files f LEFT JOIN scan_entries s ON s.object_key = f.object_key
           WHERE f.id = v.file_id AND f.workspace_id = ?1 AND (
             f.removed_at IS NOT NULL OR (s.object_key IS NOT NULL AND
              (s.stat_stamp <> v.stat_stamp OR s.preparation_suffix <> v.preparation_suffix))
           )
         )",
        params![workspace, observed],
    )?;
    if !live() {
        return Err(super::Error::Unavailable);
    }
    transaction.execute(
        "INSERT INTO file_versions(id, file_id, revision, stat_stamp, preparation_suffix, observed_at)
         SELECT s.proposed_version, f.id,
           COALESCE((SELECT max(revision) FROM file_versions WHERE file_id = f.id), 0) + 1,
           s.stat_stamp, s.preparation_suffix, ?2
         FROM scan_entries s JOIN files f ON f.workspace_id = ?1 AND f.object_key = s.object_key
         WHERE NOT EXISTS (SELECT 1 FROM file_versions v WHERE v.file_id = f.id AND v.superseded_at IS NULL)",
        params![workspace, observed],
    )?;
    if !live() {
        return Err(super::Error::Unavailable);
    }
    transaction.execute(
        "DELETE FROM analysis_results WHERE state = 'staged' AND file_version_id IN (
            SELECT v.id FROM file_versions v JOIN files f ON f.id = v.file_id
            WHERE f.workspace_id = ?1 AND v.superseded_at IS NOT NULL
         )",
        [&workspace],
    )?;
    let status = if scan.status == "complete" && !complete {
        "partial"
    } else {
        scan.status
    };
    if status != scan.status {
        transaction.execute(
            "UPDATE workspaces SET last_scan_status = ?2 WHERE id = ?1",
            params![workspace, status],
        )?;
    }
    let scan_id: i64 = transaction.query_row(
        "INSERT INTO discovery_runs(workspace_id, started_at, finished_at, status, examined, unavailable, file_count)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, count(*) FROM scan_entries RETURNING id",
        params![workspace, scan.started_at, observed, status, scan.examined as i64, scan.unavailable as i64],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO discovery_run_files(scan_id, file_version_id, display_name, size_bytes,location_json)
         SELECT ?1, v.id, s.display_name, s.size_bytes,s.location FROM scan_entries s
         JOIN files f ON f.workspace_id = ?2 AND f.object_key = s.object_key
         JOIN file_versions v ON v.file_id = f.id AND v.superseded_at IS NULL
         ORDER BY s.display_name, s.name_key",
        params![scan_id, workspace],
    )?;
    transaction.execute("DELETE FROM scan_entries", [])?;
    Ok((workspace, scan_id))
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn current_version(
        &self,
        workspace: String,
        object_key: Vec<u8>,
        stamp: Vec<u8>,
    ) -> Result<Option<String>> {
        Ok(self
            .versions_for_analysis(workspace, vec![(object_key, stamp)])
            .await?
            .pop()
            .flatten())
    }

    pub(crate) async fn versions_for_analysis(
        &self,
        workspace: String,
        identities: Vec<(Vec<u8>, Vec<u8>)>,
    ) -> Result<Vec<Option<String>>> {
        self.read(move |connection| {
            let mut statement = connection.prepare_cached(
                "SELECT v.id FROM file_versions v JOIN files f ON f.id = v.file_id
                 WHERE f.workspace_id = ?1 AND f.object_key = ?2 AND f.removed_at IS NULL
                   AND v.superseded_at IS NULL AND v.stat_stamp = ?3",
            )?;
            identities
                .into_iter()
                .map(|(object_key, stamp)| {
                    Ok(statement
                        .query_row(params![workspace, object_key, stamp], |row| row.get(0))
                        .optional()?)
                })
                .collect()
        })
        .await
    }
}

pub(super) fn replace_digest(
    transaction: &rusqlite::Transaction<'_>,
    version: &str,
    digest: [u8; 32],
) -> Result<String> {
    let at = now();
    let updated = transaction.execute(
        "UPDATE file_versions SET superseded_at = ?2 WHERE id = ?1 AND superseded_at IS NULL",
        params![version, at],
    )?;
    if updated != 1 {
        return Err(super::Error::Unavailable);
    }
    let new_version = Uuid::new_v4().to_string();
    transaction.execute(
        "INSERT INTO file_versions(id, file_id, revision, stat_stamp, preparation_suffix, source_sha256, observed_at)
         SELECT ?1, file_id, revision + 1, stat_stamp, preparation_suffix, ?3, ?4
         FROM file_versions WHERE id = ?2",
        params![new_version, version, digest.as_slice(), at],
    )?;
    transaction.execute(
        "DELETE FROM analysis_results WHERE file_version_id = ?1 AND state = 'staged'",
        [version],
    )?;
    Ok(new_version)
}

impl Store {
    pub(crate) async fn record_changed_digest(
        &self,
        version: String,
        digest: [u8; 32],
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        self.write(move |transaction| {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) { return Ok(()); }
            let current: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_versions WHERE id = ?1 AND superseded_at IS NULL)",
                [&version], |row| row.get(0),
            )?;
            if current { replace_digest(transaction, &version, digest)?; }
            Ok(())
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::tests::Directory;

    fn entry(number: u64, name: String) -> Observation {
        Observation {
            parents: vec![],
            parent_proofs: vec![],
            exact_leaf: None,
            object_key: number.to_le_bytes().to_vec(),
            name_key: name.as_bytes().to_vec(),
            display_name: name,
            extension: Some("txt".to_owned()),
            size: Some(1024),
            stamp: vec![1],
            preparation_suffix: "txt".to_owned(),
        }
    }

    fn scan(status: &'static str, files: Vec<Observation>) -> Scan {
        Scan {
            root_key: vec![1],
            label: "Fixture".to_owned(),
            started_at: now(),
            examined: files.len(),
            unavailable: 0,
            status,
            files,
            missing_tracked: Vec::new(),
        }
    }

    #[test]
    fn cancelled_reconciliation_keeps_workspace_unpublished() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let cancelled = Arc::new(AtomicBool::new(true));
            let result = store
                .reconcile_bound(
                    scan("complete", vec![entry(1, "cancelled.txt".into())]),
                    cancelled,
                )
                .await;
            assert!(result.is_err());
            let scans = store
                .read(|db| {
                    Ok(
                        db.query_row("SELECT count(*) FROM discovery_runs", [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .await
                .unwrap();
            assert_eq!(scans, 0);
        });
    }

    #[test]
    fn cancelled_after_reconciliation_rolls_back_the_scan() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let result = store
                .write(|transaction| {
                    let first = std::cell::Cell::new(true);
                    reconcile_live(
                        transaction,
                        scan("complete", vec![entry(1, "temp.txt".into())]),
                        || first.replace(false),
                    )
                })
                .await;
            assert!(result.is_err());
            assert_eq!(
                store
                    .read(|db| Ok(db
                        .query_row("SELECT count(*) FROM workspaces", [], |row| row
                            .get::<_, i64>(0))?))
                    .await
                    .unwrap(),
                0
            );
        });
    }

    #[test]
    fn indexed_invalidation_matches_reference_for_catalog_predicates() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE filesystem_steps(id INTEGER PRIMARY KEY,verification TEXT);
             CREATE TABLE filesystem_file_heads(file_id PRIMARY KEY,apply_step_id,expected_version_id);
             CREATE TABLE files(id PRIMARY KEY,workspace_id,object_key,name_key,parent_key);
             CREATE TABLE file_versions(id PRIMARY KEY,stat_stamp);
             CREATE TABLE scan_entries(object_key,stat_stamp,name_key,parent_key);
             CREATE TABLE missing_tracked_objects(object_key PRIMARY KEY);
             INSERT INTO filesystem_steps VALUES
               (1,'verified'),(2,'verified'),(3,'verified'),(4,'uncertain'),
               (5,'needsReview'),(6,'verified'),(7,'verified'),(8,'verified');
             INSERT INTO filesystem_file_heads VALUES
               (1,1,1),(2,2,2),(3,3,3),(4,4,4),(5,5,5),(6,7,6),(7,8,7);
             INSERT INTO files VALUES
               (1,'w',1,'keep',X''),(2,'w',2,'old',X''),(3,'w',3,'missing',X''),
               (4,'w',4,'tracked',X'01'),(5,'w',5,'fenced',X''),
               (6,'w',6,'new-head',X''),(7,'other',7,'other',X'');
             INSERT INTO file_versions VALUES (1,1),(2,1),(3,1),(4,1),(5,1),(6,1),(7,1);
             INSERT INTO scan_entries VALUES (1,1,'keep',X''),(2,2,'new',X'');
             INSERT INTO missing_tracked_objects VALUES (4);"
        ).unwrap();
        let run = |complete| {
            db.execute_batch("SAVEPOINT comparison").unwrap();
            db.execute(CHANGED_HEADS_SQL, ["w"]).unwrap();
            db.execute(MISSING_HEADS_SQL, params!["w", complete])
                .unwrap();
            let rows = db
                .prepare("SELECT id FROM filesystem_steps WHERE verification='changed' ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get::<_, i64>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            db.execute_batch("ROLLBACK TO comparison; RELEASE comparison")
                .unwrap();
            rows
        };
        let partial = run(false);
        let complete = run(true);
        assert_eq!(partial, [2, 4]);
        assert_eq!(complete, [2, 3, 4, 7]);
        db.execute_batch(super::super::MIGRATIONS[8]).unwrap();
        assert_eq!(run(false), partial);
        assert_eq!(run(true), complete);
    }

    #[test]
    fn reverse_apply_step_index_is_used_after_upgrade() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        let migrations = super::super::MIGRATIONS;
        super::super::migrate(&mut db, &migrations[..8]).unwrap();
        db.execute_batch(
            "CREATE TEMP TABLE scan_entries(object_key BLOB, stat_stamp BLOB, name_key BLOB, parent_key BLOB);
             CREATE INDEX scan_entries_object ON scan_entries(object_key);
             CREATE TEMP TABLE missing_tracked_objects(object_key BLOB PRIMARY KEY);",
        ).unwrap();
        let index_count = |db: &rusqlite::Connection| {
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name='filesystem_heads_apply_step'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!(index_count(&db), 0);
        super::super::migrate(&mut db, migrations).unwrap();
        assert_eq!(index_count(&db), 1);
        for (query, args) in [
            (
                super::CHANGED_HEADS_SQL,
                vec![rusqlite::types::Value::from(String::from("fixture"))],
            ),
            (
                super::MISSING_HEADS_SQL,
                vec![
                    rusqlite::types::Value::from(String::from("fixture")),
                    1.into(),
                ],
            ),
        ] {
            let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap();
            let steps = statement
                .query_map(rusqlite::params_from_iter(args), |row| {
                    row.get::<_, String>(3)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert!(
                steps
                    .iter()
                    .any(|step| step.contains("filesystem_heads_apply_step")),
                "{steps:?}"
            );
        }
    }

    #[test]
    fn reconcile_large_catalog_renames_without_rekeying_and_tombstones_only_when_complete() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let started = std::time::Instant::now();
            let workspace = store
                .reconcile(scan(
                    "complete",
                    (0..10_000)
                        .map(|number| entry(number, format!("fixture-{number}.txt")))
                        .collect(),
                ))
                .await
                .unwrap();
            eprintln!("10,000 catalog files reconciled in {:?}", started.elapsed());

            let fixture_size = store.write(|db| {
                db.execute_batch(
                    "INSERT INTO analysis_profiles VALUES ('scale-profile', 'meta', 'fixture', 'fixture', 1);
                     INSERT INTO analysis_runs(id, workspace_id, profile_id, process_id, state,
                         budget_nanos, requested_image_mode, started_at, finished_at)
                     SELECT 'scale-run', id, 'scale-profile', 'scale-process', 'completed', 10000000, 'prepared', 1, 2
                       FROM workspaces;
                     INSERT INTO analysis_run_items(id, run_id, file_version_id, ordinal, representation, state)
                     SELECT 'item-' || id, 'scale-run', id, row_number() OVER (ORDER BY id), 'standard', 'succeeded'
                       FROM file_versions ORDER BY id LIMIT 3000;
                     INSERT INTO inference_attempts(id, run_item_id, attempt_no, transport_state, accounting_state,
                         reserve_nanos, input_tokens, output_tokens, estimated_nanos, pricing_revision, reserved_at, settled_at)
                     SELECT 'attempt-' || id, id, 1, 'reply', 'reconciled', 2912000, 200, 40, 40000, 'fixture', 1, 2
                       FROM analysis_run_items;
                     INSERT INTO analysis_results(id, file_version_id, profile_id, representation, source_attempt_id,
                         state, format, coverage_json, semantic_json, created_at, published_at)
                     SELECT 'result-' || i.id, i.file_version_id, 'scale-profile', 'standard', a.id,
                         'published', 'text', json_object('kind','text','sourceBytes',1024,'coveredBytes',1024,
                           'transmittedBytes',1024,'bomRemoved',json('false'),'lineEndingsNormalized',json('false')),
                         json_object('presentation','document','semanticType','project documentation',
                           'summary',replace(hex(zeroblob(600)), '00', 'ab'), 'observations',json_array('An example'),
                           'topic','project', 'likelyPurpose',NULL,'tags',json_array('document'),'entities',json_array(),
                           'suggestedStem',NULL,'sensitivity',json_array(),'uncertainty',json_array()), 1, 2
                       FROM analysis_run_items i JOIN inference_attempts a ON a.run_item_id = i.id;",
                )?;
                let bytes: i64 = db.query_row(
                    "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                    [], |row| row.get(0),
                )?;
                Ok(bytes)
            }).await.unwrap();
            let started = std::time::Instant::now();
            let mut candidate_count = 0;
            for start in (0_u64..10_000).step_by(256) {
                let objects = (start..(start + 256).min(10_000))
                    .map(|value| value.to_le_bytes().to_vec())
                    .collect();
                candidate_count += store
                    .candidate_objects(
                        workspace.clone(),
                        "meta",
                        "fixture",
                        "fixture",
                        1,
                        "preparedImage",
                        objects,
                    )
                    .await
                    .unwrap()
                    .len();
            }
            assert_eq!(candidate_count, 3_000);
            eprintln!(
                "3,000 result candidates fetched in {:?}; fixture database {} bytes",
                started.elapsed(),
                fixture_size
            );
            let first = store
                .current_version(workspace.clone(), 0_u64.to_le_bytes().to_vec(), vec![1])
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                store
                    .reconcile(scan("partial", vec![entry(0, "renamed.txt".to_owned())]))
                    .await
                    .unwrap(),
                workspace
            );
            assert_eq!(
                store
                    .current_version(workspace.clone(), 0_u64.to_le_bytes().to_vec(), vec![1])
                    .await
                    .unwrap(),
                Some(first)
            );
            let live_count = |connection: &rusqlite::Connection| {
                Ok(connection.query_row(
                    "SELECT count(*) FROM files WHERE removed_at IS NULL",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            };
            assert_eq!(store.read(live_count).await.unwrap(), 10_000);
            store
                .reconcile(scan("complete", vec![entry(0, "renamed.txt".to_owned())]))
                .await
                .unwrap();
            assert_eq!(store.read(live_count).await.unwrap(), 1);
            let versions = store
                .read(|connection| {
                    Ok(
                        connection.query_row("SELECT count(*) FROM file_versions", [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .await
                .unwrap();
            assert_eq!(versions, 10_000);
        });
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::persistence::{MIGRATIONS, history::HistoryQuery, migrate, tests::Directory};

    #[test]
    fn history_upgrade_preserves_the_catalog_without_creating_old_scans() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            std::fs::create_dir_all(&directory.0).unwrap();
            let workspace = Uuid::new_v4();
            let file = Uuid::new_v4();
            {
                let mut db =
                    rusqlite::Connection::open(directory.0.join("movroot.sqlite3")).unwrap();
                migrate(&mut db, &MIGRATIONS[..1]).unwrap();
                db.execute("INSERT INTO workspaces(id, root_key, label, created_at, last_opened_at, last_scan_at, last_scan_status)
                    VALUES (?1, X'01', 'Fixture', 1, 2, 2, 'complete')", [workspace.to_string()]).unwrap();
                db.execute("INSERT INTO files(id, workspace_id, object_key, name_key, display_name, last_seen_at)
                    VALUES (?1, ?2, X'01', X'01', 'pre-migration.txt', 2)",
                    params![file.to_string(), workspace.to_string()]).unwrap();
            }
            let store = Store::start(&directory.0).unwrap();
            let page = serde_json::to_value(
                store
                    .history(
                        HistoryQuery::Scans {
                            workspace_id: workspace,
                        },
                        None,
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(page["rows"], serde_json::json!([]));
            let page =
                serde_json::to_value(store.history(HistoryQuery::Workspaces, None).await.unwrap())
                    .unwrap();
            assert_eq!(page["rows"][0]["files"], 1);
            let matching = serde_json::to_value(
                store
                    .search_history(HistoryQuery::Workspaces, None, "FIXTURE".into(), None)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(matching["rows"][0]["name"], "Fixture");
            let literal = serde_json::to_value(
                store
                    .search_history(HistoryQuery::Workspaces, None, "%".into(), None)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(literal["rows"], serde_json::json!([]));

            for index in 0..26 {
                let name = format!("observation-{index}.txt");
                store
                    .reconcile(Scan {
                        root_key: vec![1],
                        label: "Fixture".into(),
                        status: "complete",
                        started_at: now(),
                        examined: 1,
                        unavailable: 0,
                        missing_tracked: vec![],
                        files: vec![Observation {
                            object_key: vec![1],
                            name_key: name.as_bytes().to_vec(),
                            display_name: name,
                            stamp: vec![index],
                            preparation_suffix: "txt".into(),
                            parents: vec![],
                            parent_proofs: vec![],
                            exact_leaf: None,
                            extension: Some("txt".into()),
                            size: Some(index.into()),
                        }],
                    })
                    .await
                    .unwrap();
            }
            let first_page = serde_json::to_value(
                store
                    .history(
                        HistoryQuery::Scans {
                            workspace_id: workspace,
                        },
                        None,
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(first_page["rows"].as_array().unwrap().len(), 25);
            let last_page = serde_json::to_value(
                store
                    .history(
                        HistoryQuery::Scans {
                            workspace_id: workspace,
                        },
                        first_page["next"].as_i64(),
                    )
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(last_page["rows"].as_array().unwrap().len(), 1);
            let scan_id = last_page["rows"][0]["id"].as_i64().unwrap();
            let earliest = serde_json::to_value(
                store
                    .history(HistoryQuery::ScanFiles { scan_id }, None)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(earliest["rows"][0]["name"], "observation-0.txt");
            assert_eq!(earliest["rows"][0]["revision"], 1);
            let latest_file = store
                .read(move |db| {
                    Ok(db.query_row(
                        "SELECT display_name FROM files WHERE id = ?1",
                        [file.to_string()],
                        |r| r.get::<_, String>(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(latest_file, "observation-25.txt");
        });
    }
}

pub(crate) struct Tracked {
    pub object: Vec<u8>,
    pub leaf: String,
    pub parents: Vec<String>,
    pub proofs: crate::device::mutation::Parents,
}

impl Store {
    pub(crate) async fn tracked_locations(
        &self,
        key: Vec<u8>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Vec<Tracked>> {
        self.read(move|db|{
            let mut query=db.prepare(
                "SELECT f.object_key,f.display_name,f.parent_path_json,f.parent_proofs_json
                 FROM files f JOIN workspaces w ON w.id=f.workspace_id WHERE w.root_key=?1 AND f.parent_key<>X''
                 AND NOT EXISTS(SELECT 1 FROM filesystem_steps s JOIN filesystem_runs r ON r.id=s.run_id
                    WHERE r.workspace_id=w.id AND s.file_id=f.id AND s.state IN ('intent','needsReview'))"
            )?;
            let mut rows=query.query([key])?;
            let mut tracked=Vec::new();
            while let Some(row)=rows.next()?{
                if tracked.len() % 256 == 0 && cancelled.load(Ordering::Acquire) {
                    return Err(super::Error::Busy);
                }
                let path:String=row.get(2)?;
                let proofs:String=row.get(3)?;
                tracked.push(Tracked{object:row.get(0)?,leaf:row.get(1)?,
                    parents:serde_json::from_str(&path).map_err(|_|super::Error::Unavailable)?,
                    proofs:serde_json::from_str(&proofs).map_err(|_|super::Error::Unavailable)?});
            }
            Ok(tracked)
        }).await
    }
}
