use super::{Error, Result, Store, now};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct RunFile {
    pub version: String,
    pub representation: &'static str,
    pub digest: [u8; 32],
    pub reused: Option<Uuid>,
    pub ordinal: Option<usize>,
    pub excluded: Option<&'static str>,
}

pub(crate) struct Run {
    pub id: Uuid,
    pub workspace: String,
    pub process: Uuid,
    pub provider: &'static str,
    pub model: String,
    pub schema: String,
    pub pipeline: i64,
    pub budget: i64,
    pub image_mode: &'static str,
    pub files: Vec<RunFile>,
    pub fresh_scan: bool,
    pub parent: Option<Uuid>,
}

pub(crate) struct Usage {
    pub input: i64,
    pub output: i64,
    pub cached: Option<i64>,
    pub reasoning: Option<i64>,
    pub cost: i64,
    pub upper_estimate: bool,
}

pub(crate) struct Candidate {
    pub format: &'static str,
    pub coverage: String,
    pub semantic: serde_json::Value,
}

pub(crate) enum Reservation {
    Reserved(Uuid),
    BudgetExceeded,
    WaitForSettlement,
    Unavailable,
}

fn append_files(
    transaction: &rusqlite::Transaction<'_>,
    id: &str,
    workspace: &str,
    files: Vec<RunFile>,
) -> Result<Vec<(Uuid, String)>> {
    let mut current = transaction.prepare_cached("SELECT v.source_sha256 FROM file_versions v JOIN files f ON f.id = v.file_id
             WHERE v.id = ?1 AND v.superseded_at IS NULL AND f.workspace_id = ?2 AND f.removed_at IS NULL")?;
    let mut record_digest = transaction.prepare_cached(
        "UPDATE file_versions SET source_sha256 = ?2 WHERE id = ?1 AND source_sha256 IS NULL",
    )?;
    let mut write_item = transaction.prepare_cached("INSERT INTO analysis_run_items(id, run_id, file_version_id, ordinal, representation, state, display_name, reused_result_id, completion_source, failure_code)
             SELECT ?1, ?2, ?3, ?4, ?5, CASE WHEN ?7='notPrepared' THEN 'queued' WHEN ?7 IS NOT NULL THEN 'skipped' WHEN ?6 IS NULL THEN 'queued' ELSE 'succeeded' END, f.display_name,
                    ?6, CASE WHEN ?6 IS NULL THEN NULL ELSE 'cache' END, ?7 FROM file_versions v
             JOIN files f ON f.id = v.file_id WHERE v.id = ?3
             ON CONFLICT(run_id,ordinal) DO UPDATE SET id=excluded.id, file_version_id=excluded.file_version_id,
               representation=excluded.representation, state=excluded.state, display_name=excluded.display_name,
               reused_result_id=excluded.reused_result_id, completion_source=excluded.completion_source, failure_code=excluded.failure_code
             WHERE analysis_run_items.failure_code='notPrepared'")?;
    let mut items = Vec::with_capacity(files.len());
    for (ordinal, file) in files.into_iter().enumerate() {
        let item = Uuid::new_v4();
        let expected: Option<Option<Vec<u8>>> = current
            .query_row(params![file.version, workspace], |row| row.get(0))
            .optional()?;
        let Some(expected) = expected else {
            continue;
        };
        let version = if file.excluded.is_some() {
            file.version
        } else if expected
            .as_deref()
            .is_some_and(|digest| digest != file.digest)
        {
            super::catalog::replace_digest(transaction, &file.version, file.digest)?
        } else {
            record_digest.execute(params![file.version, file.digest.as_slice()])?;
            file.version
        };
        let saved = write_item.execute(params![
            item.to_string(),
            id,
            version,
            file.ordinal.unwrap_or(ordinal) as i64,
            file.representation,
            file.reused.map(|id| id.to_string()),
            file.excluded
        ])?;
        if saved == 1 {
            items.push((item, version));
        }
    }
    Ok(items)
}

impl Store {
    #[cfg(test)]
    pub(crate) async fn begin_run(&self, run: Run) -> Result<Vec<Uuid>> {
        Ok(self
            .begin_run_bound(run)
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    pub(crate) async fn begin_run_bound(&self, run: Run) -> Result<Vec<(Uuid, String)>> {
        self.write(move |transaction| {
            let profile: String = transaction.query_row(
                "INSERT INTO analysis_profiles VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(provider_key, model_key, semantic_schema, pipeline_revision)
                 DO UPDATE SET model_key = excluded.model_key RETURNING id",
                params![
                    Uuid::new_v4().to_string(),
                    run.provider,
                    run.model,
                    run.schema,
                    run.pipeline
                ],
                |row| row.get(0),
            )?;
            let id = run.id.to_string();
            transaction.execute(
                "INSERT INTO analysis_runs(id, workspace_id, profile_id, process_id, state,
                    budget_nanos, requested_image_mode, started_at, parent_run_id, fresh_scan)
                 VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    run.workspace,
                    profile,
                    run.process.to_string(),
                    run.budget,
                    run.image_mode,
                    now(),
                    run.parent.map(|id| id.to_string()),
                    run.fresh_scan
                ],
            )?;
            append_files(transaction, &id, &run.workspace, run.files)
        })
        .await
    }

    pub(crate) async fn append_run_file(
        &self,
        run: Uuid,
        workspace: String,
        file: RunFile,
    ) -> Result<Option<(Uuid, String)>> {
        self.write(move |transaction| {
            let id = run.to_string();
            let live: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM analysis_runs WHERE id=?1 AND workspace_id=?2 AND state='running')",
                params![id, workspace], |row| row.get(0),
            )?;
            if !live { return Err(Error::Unavailable); }
            Ok(append_files(transaction, &id, &workspace, vec![file])?.pop())
        }).await
    }

    #[cfg(test)]
    pub(crate) async fn reserve(
        &self,
        item: Uuid,
        reserve: i64,
        pricing_revision: &'static str,
    ) -> Result<Reservation> {
        self.reserve_inner(item, reserve, pricing_revision, false, false)
            .await
    }

    pub(crate) async fn reserve_scheduled(
        &self,
        item: Uuid,
        reserve: i64,
        pricing_revision: &'static str,
        retry: bool,
    ) -> Result<Reservation> {
        self.reserve_inner(item, reserve, pricing_revision, true, retry)
            .await
    }

    async fn reserve_inner(
        &self,
        item: Uuid,
        reserve: i64,
        pricing_revision: &'static str,
        scheduled: bool,
        retry: bool,
    ) -> Result<Reservation> {
        let benchmark = crate::inference::benchmark_enabled();
        let reserve = if benchmark {
            crate::inference::file::benchmark_reserve().ok_or(Error::Unavailable)?
        } else {
            reserve
        };
        let write_failed = self.write_failed.clone();
        self.write(move |transaction| {
            if write_failed.load(std::sync::atomic::Ordering::Acquire) { return Err(Error::Unavailable); }
            let item = item.to_string();
            let run: Option<(String, i64)> = transaction.query_row(
                "SELECT r.process_id, r.budget_nanos
                 FROM analysis_run_items i JOIN analysis_runs r ON r.id = i.run_id
                 JOIN file_versions v ON v.id = i.file_version_id JOIN files f ON f.id = v.file_id
                 WHERE i.id = ?1 AND i.state = 'queued'
                   AND (NOT ?2 OR ?3 OR NOT EXISTS (
                       SELECT 1 FROM analysis_run_items prior
                       JOIN analysis_runs prior_run ON prior.run_id = prior_run.id
                       JOIN inference_attempts a ON a.run_item_id = prior.id
                       WHERE prior.file_version_id = i.file_version_id
                         AND prior.representation = i.representation
                         AND (prior_run.profile_id = r.profile_id OR a.accounting_state = 'outstanding')
                         AND a.transport_state NOT IN ('reserved', 'notSent')
                         AND (r.fresh_scan=0 OR a.accounting_state='outstanding' OR NOT EXISTS (
                            SELECT 1 FROM analysis_results saved
                            WHERE saved.source_attempt_id=a.id AND saved.state='published'
                         ))
                   )) AND r.state = 'running'
                   AND v.superseded_at IS NULL AND f.removed_at IS NULL
                   AND (r.fresh_scan=1 OR NOT EXISTS (
                     SELECT 1 FROM analysis_results a WHERE a.file_version_id = v.id
                       AND a.profile_id = r.profile_id AND a.representation = i.representation
                   ))
                   AND NOT EXISTS (
                     SELECT 1 FROM analysis_run_items competing JOIN analysis_runs owner ON owner.id = competing.run_id
                     WHERE competing.file_version_id = v.id AND competing.representation = i.representation
                       AND owner.profile_id = r.profile_id AND competing.state = 'claimed'
                   )",
                params![item, scheduled, retry], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let Some((process, configured_budget)) = run else {
                return Ok(Reservation::Unavailable);
            };
            let release_limit: i64 = transaction.query_row(
                "SELECT spending_limit FROM release_preferences", [], |row| row.get(0))?;
            if benchmark && release_limit <= 0 {
                return Ok(Reservation::BudgetExceeded);
            }
            let budget = [configured_budget, release_limit].into_iter()
                .filter(|value| *value > 0).min().unwrap_or(i64::MAX);
            let accounted: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(amount),0) FROM admission_estimates WHERE ?2 OR process_id=?1",
                params![process,release_limit > 0], |row| row.get(0),
            )?;
            let outstanding: i64 = transaction.query_row(
                "SELECT amount FROM admission_outstanding",
                [], |row| row.get(0),
            )?;
            if accounted.checked_add(outstanding).and_then(|value| value.checked_add(reserve))
                .is_none_or(|value| value > budget) {
                if scheduled {
                    let live: i64 = transaction.query_row(
                        "SELECT coalesce(sum(a.reserve_nanos), 0) FROM inference_attempts a
                         JOIN analysis_run_items i ON i.id = a.run_item_id
                         WHERE i.run_id = (SELECT run_id FROM analysis_run_items WHERE id = ?1)
                           AND a.transport_state IN ('reserved', 'possibleSend')
                           AND a.accounting_state = 'outstanding'", [&item], |row| row.get(0),
                    )?;
                    if live > 0 && outstanding.checked_sub(live).filter(|amount| *amount >= 0)
                        .and_then(|amount| accounted.checked_add(amount))
                        .and_then(|value| value.checked_add(reserve)).is_some_and(|value| value <= budget) {
                        return Ok(Reservation::WaitForSettlement);
                    }
                }
                transaction.execute(
                    "UPDATE analysis_run_items SET state = 'skipped', failure_code = 'budgetExceeded' WHERE id = ?1",
                    [&item],
                )?;
                return Ok(Reservation::BudgetExceeded);
            }
            transaction.execute(
                "UPDATE analysis_run_items SET state = 'claimed' WHERE id = ?1", [&item],
            )?;
            let attempt = Uuid::new_v4();
            transaction.execute(
                "INSERT INTO inference_attempts(id, run_item_id, attempt_no,
                     transport_state, accounting_state, reserve_nanos, pricing_revision, reserved_at)
                 VALUES (?1, ?2, (SELECT COALESCE(MAX(attempt_no),0)+1 FROM inference_attempts WHERE run_item_id=?2),
                         'reserved', 'outstanding', ?3, ?4, ?5)",
                params![attempt.to_string(), item, reserve, pricing_revision, now()],
            )?;
            Ok(Reservation::Reserved(attempt))
        }).await
    }

    pub(crate) async fn requires_retry(
        &self,
        version: String,
        digest: [u8; 32],
        representation: &'static str,
        fresh_scan: bool,
    ) -> Result<bool> {
        self.read(move |db| {
            use crate::inference::file;
            Ok(db.query_row("SELECT EXISTS (
                SELECT 1 FROM file_versions current JOIN files cf ON cf.id=current.file_id
                JOIN workspaces cw ON cw.id=cf.workspace_id
                JOIN files f ON f.object_key=cf.object_key
                JOIN workspaces w ON w.id=f.workspace_id
                JOIN file_versions v ON v.file_id=f.id
                JOIN analysis_run_items i ON i.file_version_id = v.id
                JOIN analysis_runs r ON r.id = i.run_id JOIN analysis_profiles p ON p.id = r.profile_id
                JOIN inference_attempts a ON a.run_item_id = i.id
                WHERE current.id = ?1 AND v.source_sha256 = ?2 AND i.representation = ?3
                  AND v.preparation_suffix=current.preparation_suffix
                  AND (w.id=cw.id OR (hex(substr(w.root_key,1,1))='01' AND substr(w.root_key,1,17)=substr(cw.root_key,1,17))
                    OR (hex(substr(w.root_key,1,1))='02' AND substr(w.root_key,1,9)=substr(cw.root_key,1,9)))
                  AND p.provider_key = ?4 AND p.model_key = ?5 AND p.semantic_schema = ?6
                  AND (p.pipeline_revision = ?7 OR a.accounting_state = 'outstanding')
                  AND a.transport_state NOT IN ('reserved', 'notSent')
                  AND (NOT ?8 OR a.accounting_state = 'outstanding' OR NOT EXISTS (
                     SELECT 1 FROM analysis_results saved
                     WHERE saved.source_attempt_id = a.id AND saved.state = 'published'
                  ))
                )", params![version, digest.as_slice(), representation, file::PROVIDER, file::CONFIG.model,
                    file::CONFIG.name, file::CONFIG.pipeline_revision, fresh_scan], |row| row.get(0))?)
        }).await
    }

    pub(crate) async fn fail_queued(&self, item: Uuid, reason: &'static str) -> Result<()> {
        self.write(move |db| {
            db.execute("UPDATE analysis_run_items SET state = 'failed', failure_code = ?2 WHERE id = ?1 AND state = 'queued'",
                params![item.to_string(), reason])?;
            Ok(())
        }).await
    }

    pub(crate) async fn release_rate_limit(&self, attempt: Uuid) -> Result<()> {
        self.write(move |db| {
            let attempt = attempt.to_string();
            // The HTTP request reached Meta, but Meta rejected inference. Keep the
            // dispatch timestamp for request counts and release the generation hold.
            let updated = db.execute(
                "UPDATE inference_attempts
                 SET transport_state='notSent', accounting_state='released',
                     failure_code='rateLimited', settled_at=?2
                 WHERE id=?1 AND transport_state='possibleSend'
                   AND EXISTS (SELECT 1 FROM analysis_run_items
                               WHERE id=run_item_id AND state='claimed')",
                params![attempt, now()],
            )?;
            if updated != 1 {
                return Err(Error::Unavailable);
            }
            db.execute(
                "UPDATE analysis_run_items SET state='queued', failure_code=NULL
                 WHERE id=(SELECT run_item_id FROM inference_attempts WHERE id=?1)",
                [attempt],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn settle(
        &self,
        attempt: Uuid,
        sent: bool,
        failure: Option<&'static str>,
        usage: Option<Usage>,
        candidate: Option<Candidate>,
    ) -> Result<Option<Uuid>> {
        self.write(move |transaction| {
            let attempt = attempt.to_string();
            let at = now();
            let updated = super::attempts::settle_attempt(
                transaction, &attempt, at, sent, failure, usage.as_ref(),
            )?;
            if updated {
                transaction.execute(
                    "UPDATE analysis_run_items SET state = ?2, failure_code = ?3
                     WHERE id = (SELECT run_item_id FROM inference_attempts WHERE id = ?1)
                       AND state = 'claimed'",
                    params![
                        attempt,
                        if failure == Some("cancelled") {
                            "cancelled"
                        } else if failure.is_some() || !sent || candidate.is_none() {
                            "failed"
                        } else {
                            "awaitingValidation"
                        },
                        failure
                    ],
                )?;
            }
            if updated
                && let Some(candidate) = candidate
            {
                let id = Uuid::new_v4();
                let inserted = transaction.execute(
                    "INSERT INTO analysis_results(id, file_version_id, profile_id, representation,
                         source_attempt_id, state, format, coverage_json, semantic_json, created_at)
                     SELECT ?1, i.file_version_id, r.profile_id, i.representation, a.id,
                            'staged', ?3, ?4, ?5, ?6
                     FROM inference_attempts a JOIN analysis_run_items i ON i.id = a.run_item_id
                     JOIN analysis_runs r ON r.id = i.run_id
                     WHERE a.id = ?2 AND (r.fresh_scan=1 OR NOT EXISTS (
                        SELECT 1 FROM analysis_results existing
                        WHERE existing.file_version_id=i.file_version_id AND existing.profile_id=r.profile_id
                          AND existing.representation=i.representation
                     ))
                     ON CONFLICT(source_attempt_id) DO NOTHING",
                    params![
                        id.to_string(),
                        attempt,
                        candidate.format,
                        candidate.coverage,
                        candidate.semantic.to_string(),
                        at
                    ],
                )?;
                if inserted == 0 {
                    transaction.execute("UPDATE analysis_run_items SET state = 'failed', failure_code = 'resultConflict'
                        WHERE id = (SELECT run_item_id FROM inference_attempts WHERE id = ?1)
                        AND state = 'awaitingValidation'", [attempt])?;
                }
                return Ok((inserted == 1).then_some(id));
            }
            Ok(None)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{
        catalog::{Observation, Scan},
        tests::Directory,
    };

    #[test]
    fn scheduled_admission_waits_for_a_live_reserve_to_settle() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let workspace = store
                .reconcile(Scan {
                    missing_tracked: vec![],
                    root_key: vec![1],
                    label: "Fixture".into(),
                    status: "complete",
                    started_at: now(),
                    examined: 1,
                    unavailable: 0,
                    files: (1..=2)
                        .map(|number| Observation {
                            parents: vec![],
                            parent_proofs: vec![],
                            exact_leaf: None,
                            object_key: vec![number],
                            name_key: vec![number],
                            display_name: format!("{number}.txt"),
                            extension: Some("txt".into()),
                            size: Some(1),
                            stamp: vec![1],
                            preparation_suffix: "txt".into(),
                        })
                        .collect(),
                })
                .await
                .unwrap();
            let mut files = Vec::new();
            for number in 1..=2 {
                let version = store
                    .current_version(workspace.clone(), vec![number], vec![1])
                    .await
                    .unwrap()
                    .unwrap();
                files.push(RunFile {
                    version,
                    representation: "standard",
                    digest: [0; 32],
                    reused: None,
                    ordinal: None,
                    excluded: None,
                });
            }
            let run_id = Uuid::new_v4();
            let items = store
                .begin_run(Run {
                    id: run_id,
                    workspace,
                    process: Uuid::new_v4(),
                    provider: "meta",
                    model: "muse-ember-1.0".into(),
                    schema: "file_semantic_v1".into(),
                    pipeline: 1,
                    budget: 5_000_000,
                    image_mode: "prepared",
                    parent: None,
                    fresh_scan: false,
                    files,
                })
                .await
                .unwrap();
            let waiting_item = items[1];
            let reserved = match store
                .reserve_scheduled(items[0], 2_912_000, "test", false)
                .await
                .unwrap()
            {
                Reservation::Reserved(id) => id,
                _ => panic!("first slot can reserve"),
            };
            assert!(matches!(
                store
                    .reserve_scheduled(waiting_item, 2_912_000, "test", false)
                    .await
                    .unwrap(),
                Reservation::WaitForSettlement
            ));
            assert!(store.mark_possible_send(reserved).await.unwrap());
            store
                .settle(
                    reserved,
                    true,
                    None,
                    Some(Usage {
                        input: 1,
                        output: 1,
                        cached: None,
                        reasoning: None,
                        cost: 11_000,
                        upper_estimate: false,
                    }),
                    None,
                )
                .await
                .unwrap();
            let second = store
                .reserve_scheduled(waiting_item, 2_912_000, "test", false)
                .await
                .unwrap();
            assert!(matches!(second, Reservation::Reserved(_)));
        });
    }

    #[test]
    fn overlapping_admissions_cannot_overspend_and_replay_cannot_change_settlement() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let workspace = store
                .reconcile(Scan {
                    missing_tracked: vec![],
                    root_key: vec![1],
                    label: "Fixture".into(),
                    status: "complete",
                    started_at: now(),
                    examined: 1,
                    unavailable: 0,
                    files: (1..=2)
                        .map(|number| Observation {
                            parents: vec![],
                            parent_proofs: vec![],
                            exact_leaf: None,
                            object_key: vec![number],
                            name_key: vec![number],
                            display_name: format!("{number}.txt"),
                            extension: Some("txt".into()),
                            size: Some(1),
                            stamp: vec![1],
                            preparation_suffix: "txt".into(),
                        })
                        .collect(),
                })
                .await
                .unwrap();
            let mut files = Vec::new();
            for number in 1..=2 {
                let version = store
                    .current_version(workspace.clone(), vec![number], vec![1])
                    .await
                    .unwrap()
                    .unwrap();
                files.push(RunFile {
                    version,
                    representation: "standard",
                    digest: [0; 32],
                    reused: None,
                    ordinal: None,
                    excluded: None,
                });
            }
            let run_id = Uuid::new_v4();
            let workspace_id = Uuid::parse_str(&workspace).unwrap();
            let items = store
                .begin_run(Run {
                    id: run_id,
                    workspace,
                    process: Uuid::new_v4(),
                    provider: "meta",
                    model: "muse-ember-1.0".into(),
                    schema: "file_semantic_v1".into(),
                    pipeline: 1,
                    budget: 5_000_000,
                    image_mode: "prepared",
                    parent: None,
                    fresh_scan: false,
                    files,
                })
                .await
                .unwrap();
            let (first, second) = tokio::join!(
                store.reserve(items[0], 2_912_000, "test"),
                store.reserve(items[1], 2_912_000, "test"),
            );
            let (attempt, retry) = match (first.unwrap(), second.unwrap()) {
                (Reservation::Reserved(id), Reservation::BudgetExceeded) => (id, items[1]),
                (Reservation::BudgetExceeded, Reservation::Reserved(id)) => (id, items[0]),
                _ => panic!("only one reserve may fit"),
            };
            assert!(store.mark_possible_send(attempt).await.unwrap());
            assert!(!store.mark_possible_send(attempt).await.unwrap());
            store
                .settle(
                    attempt,
                    true,
                    None,
                    Some(Usage {
                        input: 10,
                        output: 20,
                        cached: None,
                        reasoning: None,
                        cost: 11_000,
                        upper_estimate: true,
                    }),
                    None,
                )
                .await
                .unwrap();
            store
                .settle(attempt, false, Some("cancelled"), None, None)
                .await
                .unwrap();
            let settlement = store.read(move |connection| {
                Ok(connection.query_row(
                    "SELECT accounting_state, estimated_nanos FROM inference_attempts WHERE id = ?1",
                    [attempt.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )?)
            }).await.unwrap();
            assert_eq!(settlement, ("reconciled".into(), 11_000));
            assert!(matches!(
                store.reserve(retry, 2_912_000, "test").await.unwrap(),
                Reservation::Unavailable
            ));
            use crate::persistence::history::HistoryQuery;
            let runs = serde_json::to_value(
                store
                    .history(HistoryQuery::Runs { workspace_id }, None)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(runs["rows"][0]["cost"], 11_000);
            let files = serde_json::to_value(
                store
                    .history(HistoryQuery::RunFiles { run_id }, None)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(files["rows"][0]["name"], "2.txt");
            assert_eq!(files["rows"][0]["historicalName"], 1);
            assert!(
                files["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["status"] == "skipped")
            );
        });
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RunEnd {
    Finished,
    Cancelled,
    Interrupted(&'static str),
    Stopped(&'static str),
}

impl Store {
    pub(crate) async fn close_run(&self, id: Uuid, end: RunEnd) -> Result<()> {
        self.write(move |transaction| {
            let id = id.to_string();
            let has_stop: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM analysis_run_items
                 WHERE run_id = ?1 AND failure_code = 'budgetExceeded')", [&id], |row| row.get(0),
            )?;
            let (pending, proposed, reason) = match end {
                RunEnd::Cancelled => ("cancelled", "cancelled", "cancelled"),
                RunEnd::Interrupted(reason) => ("interrupted", "interrupted", reason),
                RunEnd::Stopped(reason) => ("skipped", "stopped", reason),
                RunEnd::Finished if has_stop => ("skipped", "stopped", "budgetExceeded"),
                RunEnd::Finished => ("interrupted", "completed", "finished"),
            };
            transaction.execute(
                "UPDATE analysis_run_items SET state = ?2
                 WHERE run_id = ?1 AND state IN ('queued', 'claimed', 'awaitingValidation')
                   AND EXISTS (SELECT 1 FROM analysis_runs r WHERE r.id = ?1 AND r.state = 'running')",
                params![id, pending],
            )?;
            transaction.execute(
                "UPDATE analysis_runs SET state = CASE
                   WHEN ?3 = 'completed' AND EXISTS (
                       SELECT 1 FROM analysis_run_items i WHERE i.run_id = ?1 AND i.state = 'interrupted'
                   ) THEN 'interrupted' ELSE ?3 END, finished_at = ?2, stop_reason = ?4
                 WHERE id = ?1 AND state = 'running'",
                params![id, now(), proposed, reason],
            )?;
            Ok(())
        }).await
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageSummary {
    input: i64,
    output: i64,
    cached: i64,
    reasoning: i64,
    estimated: i64,
    reserved: i64,
    in_flight: i64,
    unresolved: i64,
    ambiguous: i64,
    upper_estimate: bool,
}

impl Store {
    pub(crate) async fn usage_summary(&self) -> Result<UsageSummary> {
        let process = self.process.to_string();
        self.read(move |connection| {
            Ok(connection.query_row(
                "SELECT
                 COALESCE(sum(CASE WHEN owner.process_id = ?1 THEN a.input_tokens END), 0),
                 COALESCE(sum(CASE WHEN owner.process_id = ?1 THEN a.output_tokens END), 0),
                 COALESCE(sum(CASE WHEN owner.process_id = ?1 THEN a.cached_input_tokens END), 0),
                 COALESCE(sum(CASE WHEN owner.process_id = ?1 THEN a.reasoning_tokens END), 0),
                 COALESCE(sum(CASE WHEN owner.process_id = ?1 THEN a.estimated_nanos END), 0),
                 COALESCE(sum(CASE WHEN a.accounting_state = 'outstanding' AND NOT (owner.run_state = 'running' AND owner.owner_state = 'claimed' AND a.transport_state IN ('reserved', 'possibleSend')) THEN a.reserve_nanos END), 0),
                 COALESCE(sum(CASE WHEN a.accounting_state = 'outstanding' AND owner.run_state = 'running' AND owner.owner_state = 'claimed' AND a.transport_state IN ('reserved', 'possibleSend') THEN a.reserve_nanos END), 0),
                 count(CASE WHEN a.accounting_state = 'outstanding' AND a.transport_state IN ('reply', 'failed') THEN 1 END),
                 count(CASE WHEN a.accounting_state = 'outstanding' AND (a.transport_state = 'interrupted' OR (a.transport_state = 'possibleSend' AND owner.run_state <> 'running')) THEN 1 END),
                 COALESCE(max(CASE WHEN owner.process_id = ?1 THEN a.upper_estimate END), 0)
                 FROM inference_attempts a JOIN inference_attempt_context owner ON owner.attempt_id = a.id",
                [process], |row| Ok(UsageSummary {
                    input: row.get(0)?, output: row.get(1)?, cached: row.get(2)?, reasoning: row.get(3)?,
                    estimated: row.get(4)?, reserved: row.get(5)?, in_flight: row.get(6)?, unresolved: row.get(7)?,
                    ambiguous: row.get(8)?, upper_estimate: row.get(9)?,
                }),
            )?)
        }).await
    }
}
