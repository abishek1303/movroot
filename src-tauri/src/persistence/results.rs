use super::{Result, Store, now};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use uuid::Uuid;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredResult {
    pub receipt: Uuid,
    pub published: bool,
    pub format: String,
    pub coverage: serde_json::Value,
    pub result: serde_json::Value,
    #[serde(skip)]
    pub digest: [u8; 32],
    #[serde(skip)]
    pub version: String,
}

pub(crate) struct Lookup {
    pub workspace: String,
    pub object: Vec<u8>,
    pub stamp: Vec<u8>,
    pub image_representation: &'static str,
    pub provider: &'static str,
    pub model: &'static str,
    pub schema: &'static str,
    pub pipeline: i64,
    pub receipt: Option<Uuid>,
}

impl Store {
    pub(crate) async fn lookup(&self, query: Lookup) -> Result<Option<StoredResult>> {
        self.read(move |connection| {
            let row = connection.query_row(
                "SELECT a.id, a.state, a.format, a.coverage_json, a.semantic_json, v.source_sha256, v.id
                 FROM files f JOIN file_versions v ON v.file_id = f.id
                 JOIN analysis_results a ON a.file_version_id = v.id
                    OR a.id IN (SELECT analysis_result_id FROM published_file_result_refs WHERE file_version_id=v.id)
                 JOIN analysis_profiles p ON p.id = a.profile_id
                 WHERE f.workspace_id = ?1 AND f.object_key = ?2 AND v.stat_stamp = ?3
                   AND f.removed_at IS NULL AND v.superseded_at IS NULL
                   AND p.provider_key = ?9 AND p.model_key = ?4 AND p.semantic_schema = ?5
                   AND p.pipeline_revision = ?6 AND v.source_sha256 IS NOT NULL
                   AND (a.state = 'published' OR EXISTS (
                       SELECT 1 FROM inference_attempts t JOIN analysis_run_items i ON i.id = t.run_item_id
                       JOIN analysis_runs r ON r.id = i.run_id WHERE t.id = a.source_attempt_id AND r.state <> 'running'
                   ))
                   AND ((?7='metadata' AND a.representation='metadata' AND a.file_version_id=v.id)
                      OR (?7<>'metadata' AND (a.representation IN ('standard', ?7)
                          OR (?7='originalImage' AND a.representation='preparedImage'
                              AND json_extract(a.coverage_json,'$.kind')='videoFrame'))))
                   AND (?8 IS NULL OR a.id = ?8)
                 ORDER BY (a.representation = ?7) DESC, (a.state = 'published') DESC,
                          a.published_at DESC, a.created_at DESC, a.id DESC
                 LIMIT 1",
                params![query.workspace, query.object, query.stamp, query.model, query.schema, query.pipeline,
                    query.image_representation, query.receipt.map(|id| id.to_string()), query.provider],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?, row.get::<_, String>(4)?, row.get::<_, Vec<u8>>(5)?, row.get::<_, String>(6)?)),
            ).optional()?;
            Ok(row.and_then(|(receipt, state, format, coverage, semantic, digest, version)| {
                Some(StoredResult {
                    receipt: Uuid::parse_str(&receipt).ok()?, published: state == "published", format,
                    coverage: serde_json::from_str(&coverage).ok()?,
                    result: serde_json::from_str(&semantic).ok()?,
                    digest: digest.try_into().ok()?, version,
                })
            }))
        }).await
    }

    pub(crate) async fn compatible_prior_result(
        &self,
        version: String,
        digest: [u8; 32],
        representation: &'static str,
        format: &'static str,
    ) -> Result<Option<StoredResult>> {
        self.read(move |db| {
            let profile = &crate::inference::file::CONFIG;
            let row = db.query_row(
                "SELECT a.id,a.format,a.coverage_json,a.semantic_json
                 FROM file_versions current JOIN files cf ON cf.id=current.file_id
                 JOIN workspaces cw ON cw.id=cf.workspace_id
                 JOIN files f ON f.object_key=cf.object_key
                 JOIN workspaces w ON w.id=f.workspace_id
                 JOIN file_versions prior ON prior.file_id=f.id
                 JOIN analysis_results a ON a.file_version_id=prior.id AND a.state='published'
                 JOIN analysis_profiles p ON p.id=a.profile_id
                 WHERE current.id=?1 AND current.superseded_at IS NULL AND cf.removed_at IS NULL
                 AND prior.id<>current.id AND prior.source_sha256=?2 AND prior.preparation_suffix=current.preparation_suffix
                 AND a.representation=?3 AND a.format=?4
                 AND p.provider_key=?5 AND p.model_key=?6 AND p.semantic_schema=?7 AND p.pipeline_revision=?8
                 AND (w.id=cw.id OR (hex(substr(w.root_key,1,1))='01' AND substr(w.root_key,1,17)=substr(cw.root_key,1,17))
                    OR (hex(substr(w.root_key,1,1))='02' AND substr(w.root_key,1,9)=substr(cw.root_key,1,9)))
                 ORDER BY a.published_at DESC,a.id DESC LIMIT 1",
                 params![version,digest.as_slice(),representation,format,
                    crate::inference::file::PROVIDER,profile.model,profile.name,profile.pipeline_revision],
                 |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)),
            ).optional()?;
            Ok(row.and_then(|(id,format,coverage,semantic)| Some(StoredResult {
                receipt: Uuid::parse_str(&id).ok()?, published: true, format,
                coverage: serde_json::from_str(&coverage).ok()?,
                result: serde_json::from_str(&semantic).ok()?, digest, version,
            })))
        }).await
    }

    pub(crate) async fn quarantine(&self, id: Uuid, version: String) -> Result<()> {
        self.write(move |transaction| {
            transaction.execute(
                "DELETE FROM analysis_results WHERE id = ?1 AND (file_version_id = ?2 OR id IN (
                    SELECT analysis_result_id FROM published_file_result_refs WHERE file_version_id=?2))",
                params![id.to_string(), version],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn publish(
        &self,
        id: Uuid,
        version: String,
        accepted: bool,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<bool> {
        self.publish_checked(id, version, accepted, None, move || {
            !cancelled.load(std::sync::atomic::Ordering::Acquire)
        })
        .await
    }

    pub(crate) async fn publish_checked(
        &self,
        id: Uuid,
        version: String,
        accepted: bool,
        expected_item: Option<Uuid>,
        claim: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<bool> {
        self.write(move |transaction| {
            let id = id.to_string();
            let state: Option<(String, String)> = transaction.query_row(
                "SELECT a.state, t.run_item_id FROM analysis_results a
                 JOIN file_versions v ON v.id = a.file_version_id JOIN files f ON f.id = v.file_id
                 JOIN inference_attempts t ON t.id = a.source_attempt_id
                 WHERE a.id = ?1 AND v.id = ?2 AND v.superseded_at IS NULL AND f.removed_at IS NULL",
                params![id, version], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let Some((state, item)) = state else { return Ok(false); };
            if expected_item.is_some_and(|expected| expected.to_string() != item) { return Ok(false); }
            if state == "published" { return Ok(accepted); }
            transaction.execute_batch("SAVEPOINT publication")?;
            if accepted {
                transaction.execute("UPDATE analysis_results SET state = 'published', published_at = ?2 WHERE id = ?1",
                    params![id, now()])?;
            } else {
                transaction.execute("DELETE FROM analysis_results WHERE id = ?1", [id])?;
            }
            transaction.execute("UPDATE analysis_run_items SET state = ?2, failure_code = ?3,
                         completion_source = CASE WHEN ?2 = 'succeeded' THEN 'provider' ELSE NULL END
                    WHERE id = ?1 AND state = 'awaitingValidation'",
                params![item, if accepted { "succeeded" } else { "failed" }, (!accepted).then_some("schemaMismatch")])?;
            if !claim() {
                transaction.execute_batch("ROLLBACK TO publication; RELEASE publication")?;
                return Ok(false);
            }
            transaction.execute_batch("RELEASE publication")?;
            Ok(true)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{
        catalog::{Observation, Scan},
        runs::{Candidate, Reservation, Run, RunFile, Usage},
        tests::Directory,
    };
    use std::sync::{Arc, atomic::AtomicBool};

    const KEY: &str = "MOVROOT_CRASH_RECOVERY_TEST_DATABASE";
    const PHASE: &str = "MOVROOT_CRASH_RECOVERY_TEST_PHASE";

    fn lookup(workspace: String) -> Lookup {
        Lookup {
            workspace,
            object: vec![1],
            stamp: vec![1],
            image_representation: "preparedImage",
            provider: "meta",
            model: "fixture",
            schema: "fixture",
            pipeline: 1,
            receipt: None,
        }
    }

    #[test]
    fn crash_child_stages_provider_reply() {
        let Some(directory) = std::env::var_os(KEY) else {
            return;
        };
        tauri::async_runtime::block_on(async {
            let store = Store::start(std::path::Path::new(&directory)).unwrap();
            let workspace = store
                .reconcile(Scan {
                    missing_tracked: vec![],
                    root_key: vec![1],
                    label: "Crash fixture".into(),
                    status: "complete",
                    started_at: now(),
                    examined: 1,
                    unavailable: 0,
                    files: vec![Observation {
                        parents: vec![],
                        parent_proofs: vec![],
                        exact_leaf: None,
                        object_key: vec![1],
                        name_key: b"file.txt".to_vec(),
                        display_name: "file.txt".into(),
                        extension: Some("txt".into()),
                        size: Some(1),
                        stamp: vec![1],
                        preparation_suffix: "txt".into(),
                    }],
                })
                .await
                .unwrap();
            let version = store
                .current_version(workspace.clone(), vec![1], vec![1])
                .await
                .unwrap()
                .unwrap();
            let items = store
                .begin_run(Run {
                    id: Uuid::new_v4(),
                    workspace,
                    process: store.process,
                    provider: "meta",
                    model: "fixture".into(),
                    schema: "fixture".into(),
                    pipeline: 1,
                    budget: 10_000_000,
                    image_mode: "prepared",
                    parent: None,
                    fresh_scan: false,
                    files: vec![RunFile {
                        version: version.clone(),
                        representation: "standard",
                        digest: [7; 32],
                        reused: None,
                        ordinal: None,
                        excluded: None,
                    }],
                })
                .await
                .unwrap();
            let phase = std::env::var(PHASE).unwrap_or_default();
            if phase == "beforeReserve" {
                std::process::exit(79);
            }
            let Reservation::Reserved(attempt) =
                store.reserve(items[0], 2_912_000, "fixture").await.unwrap()
            else {
                panic!("expected reserve")
            };
            if phase == "reserved" {
                std::process::exit(79);
            }
            assert!(store.mark_possible_send(attempt).await.unwrap());
            if phase == "possibleSend" {
                std::process::exit(79);
            }
            let receipt = store
                .settle(
                    attempt,
                    true,
                    None,
                    Some(Usage {
                        input: 200,
                        output: 40,
                        cached: None,
                        reasoning: None,
                        cost: 40_000,
                        upper_estimate: true,
                    }),
                    Some(Candidate {
                        format: "text",
                        coverage: "{\"kind\":\"text\"}".into(),
                        semantic: serde_json::json!({"summary": "Recovered"}),
                    }),
                )
                .await
                .unwrap()
                .unwrap();
            if phase == "published" {
                store
                    .publish(receipt, version, true, Arc::new(AtomicBool::new(false)))
                    .await
                    .unwrap();
            }
            std::process::exit(79);
        });
    }

    #[test]
    fn restart_keeps_only_committed_reserves_and_published_results() {
        for (phase, reserved, published) in [
            ("beforeReserve", 0, 0),
            ("reserved", 0, 0),
            ("possibleSend", 2_912_000, 0),
            ("published", 0, 1),
        ] {
            let directory = Directory::new();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "persistence::results::tests::crash_child_stages_provider_reply",
                ])
                .env(KEY, &directory.0)
                .env(PHASE, phase)
                .output()
                .unwrap();
            assert_eq!(
                child.status.code(),
                Some(79),
                "{phase}: {}",
                String::from_utf8_lossy(&child.stdout)
            );
            tauri::async_runtime::block_on(async {
                let store = Store::start(&directory.0).unwrap();
                let actual = store.read(|db| Ok(db.query_row(
                    "SELECT
                       (SELECT COALESCE(sum(reserve_nanos), 0) FROM inference_attempts WHERE accounting_state = 'outstanding'),
                       (SELECT count(*) FROM analysis_results WHERE state = 'published')",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )?)).await.unwrap();
                assert_eq!(actual, (reserved, published), "{phase}");
            });
        }
    }

    #[test]
    fn restores_staged_reply_after_process_exit_and_publishes_once() {
        let directory = Directory::new();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::results::tests::crash_child_stages_provider_reply",
            ])
            .env(KEY, &directory.0)
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(79),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        tauri::async_runtime::block_on(async {
            let store = Store::start(&directory.0).unwrap();
            let workspace = store
                .read(|db| {
                    Ok(db.query_row("SELECT id FROM workspaces", [], |row| {
                        row.get::<_, String>(0)
                    })?)
                })
                .await
                .unwrap();
            let staged = store
                .lookup(lookup(workspace.clone()))
                .await
                .unwrap()
                .unwrap();
            assert!(!staged.published);
            assert_eq!(staged.digest, [7; 32]);
            assert_eq!(staged.result["summary"], "Recovered");
            let revoked = || Arc::new(AtomicBool::new(true));
            let current = || Arc::new(AtomicBool::new(false));
            assert!(
                !store
                    .publish(staged.receipt, staged.version.clone(), true, revoked())
                    .await
                    .unwrap()
            );
            assert!(
                store
                    .publish(staged.receipt, staged.version.clone(), true, current())
                    .await
                    .unwrap()
            );
            assert!(
                store
                    .publish(staged.receipt, staged.version.clone(), true, current())
                    .await
                    .unwrap()
            );
            assert!(
                !store
                    .publish(staged.receipt, staged.version, false, current())
                    .await
                    .unwrap()
            );
            assert!(
                store
                    .lookup(lookup(workspace))
                    .await
                    .unwrap()
                    .unwrap()
                    .published
            );
            let history = store.read(|db| Ok(db.query_row(
                "SELECT r.state, i.state, a.estimated_nanos FROM analysis_runs r
                 JOIN analysis_run_items i ON i.run_id = r.id JOIN inference_attempts a ON a.run_item_id = i.id",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?)),
            )?)).await.unwrap();
            assert_eq!(
                history,
                ("interrupted".into(), "interrupted".into(), 40_000)
            );
        });
    }
}

impl Store {
    pub(crate) async fn candidate_objects(
        &self,
        workspace: String,
        provider: &'static str,
        model: &'static str,
        schema: &'static str,
        pipeline: i64,
        representation: &'static str,
        objects: Vec<Vec<u8>>,
    ) -> Result<std::collections::HashSet<Vec<u8>>> {
        let objects = serde_json::to_string(
            &objects
                .into_iter()
                .map(|key| {
                    key.iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|_| super::Error::Unavailable)?;
        self.read(move |connection| {
            let query = "SELECT f.object_key FROM files f JOIN file_versions v ON v.file_id = f.id
                 WHERE f.workspace_id = ?1 AND f.removed_at IS NULL AND v.superseded_at IS NULL
                   AND f.object_key IN (SELECT unhex(value) FROM json_each(?7))
                   AND EXISTS (
                      SELECT 1 FROM (
                          SELECT file_version_id,profile_id,representation FROM analysis_results WHERE state='staged'
                          UNION ALL SELECT file_version_id,profile_id,representation FROM published_file_result_refs
                      ) a JOIN analysis_profiles p ON p.id = a.profile_id
                      WHERE a.file_version_id = v.id AND a.representation IN ('standard', ?5)
                        AND p.provider_key = ?6 AND p.model_key = ?2 AND p.semantic_schema = ?3
                        AND p.pipeline_revision = ?4
                   )";
            let mut statement = connection.prepare(query)?;
            let rows = statement.query_map(params![workspace, model, schema, pipeline, representation, provider, objects], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }
}
