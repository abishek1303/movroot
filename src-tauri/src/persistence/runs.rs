use super::{Error, Result, Store, now};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

pub(crate) struct RunFile {
    pub version: String,
    pub representation: &'static str,
    pub digest: [u8; 32],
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
    Unavailable,
}

impl Store {
    pub(crate) async fn begin_run(&self, run: Run) -> Result<Vec<Uuid>> {
        self.write(move |transaction| {
            let profile: String = transaction.query_row(
                "INSERT INTO analysis_profiles VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(provider_key, model_key, semantic_schema, pipeline_revision)
                 DO UPDATE SET model_key = excluded.model_key RETURNING id",
                params![Uuid::new_v4().to_string(), run.provider, run.model, run.schema, run.pipeline],
                |row| row.get(0),
            )?;
            let id = run.id.to_string();
            transaction.execute(
                "INSERT INTO analysis_runs(id, workspace_id, profile_id, process_id, state,
                    budget_nanos, requested_image_mode, started_at)
                 VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6, ?7)",
                params![id, run.workspace, profile, run.process.to_string(), run.budget, run.image_mode, now()],
            )?;
            let mut items = Vec::with_capacity(run.files.len());
            for (ordinal, file) in run.files.into_iter().enumerate() {
                let item = Uuid::new_v4();
                let expected: Option<Option<Vec<u8>>> = transaction.query_row(
                    "SELECT v.source_sha256 FROM file_versions v JOIN files f ON f.id = v.file_id
                     WHERE v.id = ?1 AND v.superseded_at IS NULL AND f.workspace_id = ?2 AND f.removed_at IS NULL",
                    params![file.version, run.workspace], |row| row.get(0),
                ).optional()?;
                let Some(expected) = expected else { return Err(Error::Unavailable); };
                let version = if expected.as_deref().is_some_and(|digest| digest != file.digest) {
                    super::catalog::replace_digest(transaction, &file.version, file.digest)?
                } else {
                    transaction.execute(
                        "UPDATE file_versions SET source_sha256 = ?2 WHERE id = ?1 AND source_sha256 IS NULL",
                        params![file.version, file.digest.as_slice()],
                    )?;
                    file.version
                };
                transaction.execute(
                    "INSERT INTO analysis_run_items(id, run_id, file_version_id, ordinal, representation, state, display_name)
                     SELECT ?1, ?2, ?3, ?4, ?5, 'queued', f.display_name FROM file_versions v
                     JOIN files f ON f.id = v.file_id WHERE v.id = ?3",
                    params![item.to_string(), id, version, ordinal as i64, file.representation],
                )?;
                items.push(item);
            }
            Ok(items)
        }).await
    }

    pub(crate) async fn reserve(
        &self,
        item: Uuid,
        reserve: i64,
        pricing_revision: &'static str,
    ) -> Result<Reservation> {
        let write_failed = self.write_failed.clone();
        self.write(move |transaction| {
            if write_failed.load(std::sync::atomic::Ordering::Acquire) { return Err(Error::Unavailable); }
            let item = item.to_string();
            let run: Option<(String, i64)> = transaction.query_row(
                "SELECT r.process_id, r.budget_nanos
                 FROM analysis_run_items i JOIN analysis_runs r ON r.id = i.run_id
                 JOIN file_versions v ON v.id = i.file_version_id JOIN files f ON f.id = v.file_id
                 WHERE i.id = ?1 AND i.state = 'queued' AND r.state = 'running'
                   AND v.superseded_at IS NULL AND f.removed_at IS NULL
                   AND NOT EXISTS (
                     SELECT 1 FROM analysis_results a WHERE a.file_version_id = v.id
                       AND a.profile_id = r.profile_id AND a.representation = i.representation
                   )
                   AND NOT EXISTS (
                     SELECT 1 FROM analysis_run_items competing JOIN analysis_runs owner ON owner.id = competing.run_id
                     WHERE competing.file_version_id = v.id AND competing.representation = i.representation
                       AND owner.profile_id = r.profile_id AND competing.state = 'claimed'
                   )",
                [&item], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let Some((process, budget)) = run else {
                return Ok(Reservation::Unavailable);
            };
            let accounted: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(a.estimated_nanos), 0) FROM inference_attempts a
                 JOIN analysis_run_items i ON i.id = a.run_item_id
                 JOIN analysis_runs r ON r.id = i.run_id
                 WHERE r.process_id = ?1 AND a.accounting_state = 'reconciled'",
                [process], |row| row.get(0),
            )?;
            let outstanding: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(reserve_nanos), 0) FROM inference_attempts
                 WHERE accounting_state = 'outstanding'",
                [], |row| row.get(0),
            )?;
            if accounted.checked_add(outstanding).and_then(|value| value.checked_add(reserve))
                .is_none_or(|value| value > budget) {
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
                 VALUES (?1, ?2, 1, 'reserved', 'outstanding', ?3, ?4, ?5)",
                params![attempt.to_string(), item, reserve, pricing_revision, now()],
            )?;
            Ok(Reservation::Reserved(attempt))
        }).await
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
            let transport = if !sent {
                "notSent"
            } else if failure.is_some() {
                "failed"
            } else {
                "reply"
            };
            let accounting = if !sent {
                "released"
            } else if usage.is_some() {
                "reconciled"
            } else {
                "outstanding"
            };
            let updated = transaction.execute(
                "UPDATE inference_attempts SET transport_state = ?2, accounting_state = ?3,
                    failure_code = ?4, settled_at = ?5, dispatched_at = CASE WHEN ?6 THEN ?5 END,
                    input_tokens = ?7, output_tokens = ?8, cached_input_tokens = ?9,
                    reasoning_tokens = ?10, estimated_nanos = ?11, upper_estimate = ?12
                 WHERE id = ?1 AND transport_state IN ('reserved', 'possibleSend')",
                params![
                    attempt,
                    transport,
                    accounting,
                    failure,
                    at,
                    sent,
                    usage.as_ref().map(|u| u.input),
                    usage.as_ref().map(|u| u.output),
                    usage.as_ref().and_then(|u| u.cached),
                    usage.as_ref().and_then(|u| u.reasoning),
                    usage.as_ref().map(|u| u.cost),
                    usage.is_some_and(|u| u.upper_estimate)
                ],
            )?;
            if updated == 1 {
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
            if updated == 1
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
                     WHERE a.id = ?2
                     ON CONFLICT(file_version_id, profile_id, representation) DO NOTHING",
                    params![
                        id.to_string(),
                        attempt,
                        candidate.format,
                        candidate.coverage,
                        candidate.semantic.to_string(),
                        at
                    ],
                )?;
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
    fn overlapping_admissions_cannot_overspend_and_replay_cannot_change_settlement() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let workspace = store
                .reconcile(Scan {
                    root_key: vec![1],
                    label: "Fixture".into(),
                    status: "complete",
                    started_at: now(),
                    examined: 1,
                    unavailable: 0,
                    files: (1..=2)
                        .map(|number| Observation {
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
    Interrupted,
}

impl Store {
    pub(crate) async fn close_run(&self, id: Uuid, end: RunEnd) -> Result<()> {
        self.write(move |transaction| {
            let id = id.to_string();
            let has_stop: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM analysis_run_items
                 WHERE run_id = ?1 AND failure_code IN (
                   'budgetExceeded', 'rateLimited', 'authentication', 'accessDenied', 'busy', 'staleSession'
                 ))", [&id], |row| row.get(0),
            )?;
            let (pending, proposed, reason) = match end {
                RunEnd::Cancelled => ("cancelled", "cancelled", "cancelled"),
                RunEnd::Interrupted => ("interrupted", "interrupted", "revoked"),
                RunEnd::Finished if has_stop => ("skipped", "stopped", "admissionStopped"),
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
                 COALESCE(sum(CASE WHEN r.process_id = ?1 THEN a.input_tokens END), 0),
                 COALESCE(sum(CASE WHEN r.process_id = ?1 THEN a.output_tokens END), 0),
                 COALESCE(sum(CASE WHEN r.process_id = ?1 THEN a.cached_input_tokens END), 0),
                 COALESCE(sum(CASE WHEN r.process_id = ?1 THEN a.reasoning_tokens END), 0),
                 COALESCE(sum(CASE WHEN r.process_id = ?1 THEN a.estimated_nanos END), 0),
                 COALESCE(sum(CASE WHEN a.accounting_state = 'outstanding' AND a.transport_state <> 'reserved' THEN a.reserve_nanos END), 0),
                 COALESCE(sum(CASE WHEN a.accounting_state = 'outstanding' AND a.transport_state = 'reserved' THEN a.reserve_nanos END), 0),
                 count(CASE WHEN a.accounting_state = 'outstanding' AND a.transport_state IN ('reply', 'failed') THEN 1 END),
                 count(CASE WHEN a.accounting_state = 'outstanding' AND a.transport_state IN ('interrupted', 'possibleSend') THEN 1 END),
                 COALESCE(max(CASE WHEN r.process_id = ?1 THEN a.upper_estimate END), 0)
                 FROM inference_attempts a JOIN analysis_run_items i ON i.id = a.run_item_id
                 JOIN analysis_runs r ON r.id = i.run_id",
                [process], |row| Ok(UsageSummary {
                    input: row.get(0)?, output: row.get(1)?, cached: row.get(2)?, reasoning: row.get(3)?,
                    estimated: row.get(4)?, reserved: row.get(5)?, in_flight: row.get(6)?, unresolved: row.get(7)?,
                    ambiguous: row.get(8)?, upper_estimate: row.get(9)?,
                }),
            )?)
        }).await
    }
}
