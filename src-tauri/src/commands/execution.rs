use crate::{
    commands::file_analysis::ReviewSlot,
    device::{DeviceError, DeviceState, mutation::Lease},
    execution::contracts::{Action, Move, Request},
    persistence::{Store, execution::Outcome},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Registry {
    task: Mutex<Option<Arc<Task>>>,
    fenced: AtomicBool,
}

struct Task {
    id: Uuid,
    request: Request,
    stopped: Mutex<bool>,
    cancelling: AtomicBool,
    status: Mutex<Status>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    task_id: Uuid,
    run_id: Option<Uuid>,
    phase: &'static str,
    reason: Option<&'static str>,
    counts: Counts,
    cursor: usize,
    high_water: usize,
    rows: Vec<Row>,
    issues: Vec<Issue>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Issue {
    pub file: String,
    pub reason: &'static str,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    total: usize,
    completed: usize,
    failed: usize,
    skipped: usize,
    pending: usize,
    needs_review: usize,
    directories_created: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    step_id: i64,
    from: String,
    to: String,
    state: &'static str,
    reason: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Started {
    task_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskRequest {
    scope_id: Uuid,
    task_id: Uuid,
    #[serde(default)]
    after: usize,
}

fn terminal(phase: &str) -> bool {
    !matches!(phase, "checking" | "running" | "stopping")
}

fn task(window: &WebviewWindow, request: &TaskRequest) -> Result<Arc<Task>, &'static str> {
    if window.label() != "main"
        || window
            .state::<DeviceState>()
            .catalog_workspace(&request.scope_id.to_string())
            .is_err()
    {
        return Err("scopeInactive");
    }
    window
        .state::<Registry>()
        .task
        .lock()
        .unwrap()
        .as_ref()
        .filter(|task| {
            task.request.binding.scope_id == request.scope_id && task.id == request.task_id
        })
        .cloned()
        .ok_or("scopeInactive")
}

#[tauri::command]
pub(crate) fn organization_execution_updates(
    window: WebviewWindow,
    request: TaskRequest,
) -> Result<impl Serialize, &'static str> {
    let task = task(&window, &request)?;
    let status = task.status.lock().unwrap();
    let high_water = status.rows.len() + status.issues.len();
    if request.after > high_water {
        return Err("invalidRequest");
    }
    let end = (request.after + 64).min(high_water);
    let issue_start = request.after.saturating_sub(status.rows.len());
    let issue_end = end.saturating_sub(status.rows.len());
    Ok(Status {
        rows: status.rows[request.after.min(status.rows.len())..end.min(status.rows.len())]
            .to_vec(),
        issues: status.issues[issue_start..issue_end].to_vec(),
        counts: status.counts.clone(),
        cursor: end,
        high_water,
        task_id: status.task_id,
        run_id: status.run_id,
        phase: status.phase,
        reason: status.reason,
    })
}

#[tauri::command]
pub(crate) fn cancel_organization_execution(
    window: WebviewWindow,
    request: TaskRequest,
) -> Result<(), &'static str> {
    let task = task(&window, &request)?;
    *task.stopped.lock().unwrap() = true;
    task.cancelling.store(true, Ordering::Release);
    let mut status = task.status.lock().unwrap();
    if !terminal(status.phase) {
        status.phase = "stopping";
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn start_organization_execution(
    window: WebviewWindow,
    request: Request,
) -> Result<Started, &'static str> {
    if window.label() != "main" {
        return Err("scopeInactive");
    }
    let registry = window.state::<Registry>();
    let store = window
        .state::<Result<Store, crate::persistence::Error>>()
        .as_ref()
        .map_err(|_| "journalUnavailable")?
        .clone();
    if registry.fenced.load(Ordering::Acquire) || store.write_failed.load(Ordering::Acquire) {
        return Err("journalUnavailable");
    }
    let mut active = registry.task.lock().unwrap();
    window
        .state::<DeviceState>()
        .catalog_workspace(&request.binding.scope_id.to_string())
        .map_err(|_| "scopeInactive")?;
    if let Some(task) = active.as_ref() {
        if task.request.request_id == request.request_id {
            if serde_json::to_value(task.request).ok() != serde_json::to_value(request).ok() {
                return Err("invalidRequest");
            }
            return Ok(Started { task_id: task.id });
        }
        if !terminal(task.status.lock().unwrap().phase) {
            return Err("busy");
        }
    }
    let lease = window
        .state::<DeviceState>()
        .mutation_lease(request.binding.scope_id, request.binding.listing_generation)
        .map_err(code)?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_running()
        || window.state::<super::organization::Registry>().is_running()
    {
        return Err("busy");
    }
    let id = Uuid::new_v4();
    let task = Arc::new(Task {
        id,
        request,
        stopped: Mutex::new(false),
        cancelling: AtomicBool::new(false),
        status: Mutex::new(Status {
            task_id: id,
            run_id: None,
            phase: "checking",
            reason: None,
            counts: Counts::default(),
            cursor: 0,
            high_water: 0,
            rows: Vec::new(),
            issues: Vec::new(),
        }),
    });
    *active = Some(task.clone());
    drop(active);
    tauri::async_runtime::spawn(async move {
        let worker = task.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let lease = Arc::new(lease);
            let result = tauri::async_runtime::block_on(run(&store, &lease, &worker));
            drop(lease);
            result
        })
        .await;
        let (phase, reason) =
            result
                .unwrap_or(Err("journalUnavailable"))
                .unwrap_or_else(|reason| {
                    if reason == "journalUnavailable"
                        && task.status.lock().unwrap().run_id.is_some()
                    {
                        window
                            .state::<Registry>()
                            .fenced
                            .store(true, Ordering::Release);
                        ("interrupted", Some(reason))
                    } else {
                        ("blocked", Some(reason))
                    }
                });
        let mut status = task.status.lock().unwrap();
        status.phase = phase;
        status.reason = reason;
    });
    Ok(Started { task_id: id })
}

fn code(error: DeviceError) -> &'static str {
    match error {
        DeviceError::Busy => "busy",
        DeviceError::ScopeInactive => "scopeInactive",
        DeviceError::TargetOccupied => "targetOccupied",
        DeviceError::ResourceChanged | DeviceError::UnknownFile => "sourceChanged",
        DeviceError::UnsupportedResource | DeviceError::LimitExceeded => "unsupportedResource",
        DeviceError::PermissionDenied => "permissionDenied",
        DeviceError::Cancelled => "cancelled",
        _ => "filesystemUnavailable",
    }
}

fn source(lease: &Lease, item: &Move, cancel: &AtomicBool) -> Result<(), &'static str> {
    let source = lease
        .observe_bound(&item.from, &item.from_parents, cancel)
        .map_err(code)?
        .ok_or("sourceChanged")?;
    if source.object != item.object || source.stamp != item.stamp || source.digest != item.digest {
        return Err("sourceChanged");
    }
    Ok(())
}

fn current(lease: &Lease, item: &Move, cancel: &AtomicBool) -> Result<(), &'static str> {
    source(lease, item, cancel)?;
    if !lease
        .absent_bound(&item.to, &item.to_parents)
        .map_err(code)?
    {
        return Err("targetOccupied");
    }
    Ok(())
}

type FolderProofs = std::collections::HashMap<String, Option<crate::device::mutation::Parents>>;

fn folder_preflight(
    lease: &Lease,
    folders: &[crate::execution::contracts::Folder],
) -> Result<FolderProofs, &'static str> {
    use crate::device::{Destination, mutation::components};
    let mut proofs = FolderProofs::new();
    for folder in folders {
        let names = components(&folder.path).map_err(code)?;
        let before = lease.directory(&names).map_err(code)?;
        match &folder.approval_identity {
            Some(expected) if before == Destination::Directory(expected.clone()) => {
                let chain = lease.parents(&names).map_err(code)?;
                if lease.directory(&names).map_err(code)? != before
                    || lease.parents(&names).map_err(code)? != chain
                {
                    return Err("directoryChanged");
                }
                proofs.insert(folder.path.clone(), Some(chain));
            }
            None if before == Destination::Missing => {
                proofs.insert(folder.path.clone(), None);
            }
            _ => return Err("directoryChanged"),
        }
    }
    Ok(proofs)
}

fn directory_of(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(dir, _)| dir)
}

async fn prepare_destination(
    lease: &Lease,
    store: &Store,
    task: &Task,
    item: &mut Move,
    folders: &std::collections::HashMap<String, crate::execution::contracts::Folder>,
    proofs: &mut FolderProofs,
    failed: &mut std::collections::HashSet<String>,
    next: &mut usize,
) -> Result<(), &'static str> {
    let Some(path) = directory_of(&item.to) else {
        return Ok(());
    };
    let parts = crate::device::mutation::components(path).map_err(code)?;
    let mut parent = Vec::new();
    for end in 1..=parts.len() {
        let name = parts[..end].join("/");
        if failed.contains(&name) {
            return Err("dependencyFailed");
        }
        if let Some(Some(found)) = proofs.get(&name) {
            if found.len() != parent.len() + 1 || !found.starts_with(&parent) {
                return Err("directoryChanged");
            }
            parent = found.clone();
            continue;
        }
        if task.cancelling.load(Ordering::Acquire) || !lease.live() {
            return Err("cancelled");
        }
        let folder = folders.get(&name).ok_or("directoryChanged")?;
        let step = store
            .arm_directory(task.id, folder.clone(), *next, parent.clone())
            .await
            .map_err(|_| "journalUnavailable")?;
        *next += 1;
        if store.write_failed.load(Ordering::Acquire) {
            return Err("journalUnavailable");
        }
        let issued = AtomicBool::new(false);
        let result = lease.mkdir(&name, &parent, || {
            let allowed = !*task.stopped.lock().unwrap();
            issued.store(allowed, Ordering::Release);
            allowed
        });
        match result {
            Ok(key) => {
                store
                    .record_directory(step, "done", Some(key.clone()), None, false)
                    .await
                    .map_err(|_| "journalUnavailable")?;
                parent.push(key);
                proofs.insert(name.clone(), Some(parent.clone()));
                let mut status = task.status.lock().unwrap();
                status.counts.directories_created += 1;
                status.rows.push(Row {
                    step_id: step,
                    from: String::new(),
                    to: name,
                    state: "done",
                    reason: None,
                });
            }
            Err(error) => {
                let (state, reason) = if !issued.load(Ordering::Acquire) {
                    ("failed", code(error))
                } else if error == DeviceError::TargetOccupied {
                    ("failed", "targetOccupied")
                } else {
                    ("needsReview", "unexpectedMutation")
                };
                store
                    .record_directory(step, state, None, Some(reason), false)
                    .await
                    .map_err(|_| "journalUnavailable")?;
                let mut status = task.status.lock().unwrap();
                status.rows.push(Row {
                    step_id: step,
                    from: String::new(),
                    to: name.clone(),
                    state,
                    reason: Some(reason),
                });
                if state == "needsReview" {
                    status.counts.needs_review += 1;
                }
                failed.insert(name);
                return Err(reason);
            }
        }
    }
    item.to_parents = parent;
    Ok(())
}

async fn run(
    store: &Store,
    lease: &Arc<Lease>,
    task: &Arc<Task>,
) -> Result<(&'static str, Option<&'static str>), &'static str> {
    if let Some(id) = store
        .prior_execution(lease.workspace.clone(), task.request)
        .await
        .map_err(|_| "approvalChanged")?
    {
        task.status.lock().unwrap().run_id = Some(id);
        return Ok(("noChanges", Some("alreadyApplied")));
    }
    lease.supported().map_err(code)?;
    let candidate = if let Action::Apply {
        plan_id,
        edit_revision,
    } = task.request.action
    {
        let draft = store
            .read_organization(lease.workspace.clone(), None)
            .await
            .map_err(|_| "approvalChanged")?
            .ok_or("approvalChanged")?;
        if draft["id"].as_str() != Some(&plan_id.to_string()) || draft["revision"] != edit_revision
        {
            return Err("approvalChanged");
        }
        if draft["approved"] == true {
            None
        } else {
            let validation = Uuid::new_v4();
            let mut issues = Vec::new();
            let result = super::organization::organization_approval_data(
                store,
                lease,
                plan_id,
                edit_revision,
                validation,
                &task.cancelling,
                &mut issues,
            )
            .await;
            task.status.lock().unwrap().issues = issues;
            let (payload, digest) = result?;
            Some((payload.to_string(), digest.to_vec(), validation.to_string()))
        }
    } else {
        None
    };
    let batch = store
        .execution_candidate(
            lease.workspace.clone(),
            task.request.action,
            candidate.clone(),
        )
        .await
        .map_err(|error| {
            if error == crate::persistence::Error::Incompatible {
                "unsupportedResource"
            } else {
                "approvalChanged"
            }
        })?;
    let undo = matches!(task.request.action, Action::Undo { .. });
    let mut batch = batch;
    let folder_proofs = folder_preflight(lease, &batch.folders)?;
    let mut blocked = 0;
    let mut eligible = Vec::with_capacity(batch.moves.len());
    let listing = lease.listed();
    for mut item in std::mem::take(&mut batch.moves) {
        if *task.stopped.lock().unwrap() || !lease.live() {
            return Ok(("cancelled", None));
        }
        let checked = listing
            .get(&item.from)
            .filter(|(object, stamp)| *object == item.object && *stamp == item.stamp)
            .ok_or("sourceChanged")
            .and_then(|_| {
                if !undo {
                    if let Some(directory) = directory_of(&item.to) {
                        match folder_proofs.get(directory).ok_or("directoryChanged")? {
                            Some(proofs) => item.to_parents = proofs.clone(),
                            None => {
                                source(lease, &item, &task.cancelling)?;
                                let parts =
                                    crate::device::mutation::components(&item.to).map_err(code)?;
                                return if lease.directory(&parts).map_err(code)?
                                    == crate::device::Destination::Missing
                                {
                                    Ok(())
                                } else {
                                    Err("targetOccupied")
                                };
                            }
                        }
                    }
                }
                current(lease, &item, &task.cancelling)
            });
        match checked {
            Ok(()) => eligible.push(item),
            Err("cancelled") => return Ok(("cancelled", Some("cancelled"))),
            Err(reason) if !undo => task.status.lock().unwrap().issues.push(Issue {
                file: item.file,
                reason,
            }),
            Err(_) => blocked += 1,
        }
    }
    if !task.status.lock().unwrap().issues.is_empty() {
        return Err("validationFailed");
    }
    batch.moves = eligible;
    if batch.moves.is_empty() {
        return Ok(("noChanges", (blocked > 0).then_some("sourceChanged")));
    }
    let auth: [u8; 32] = Sha256::digest(
        serde_json::to_vec(&(
            1,
            task.id,
            task.request,
            &lease.workspace,
            lease.root_identity().map_err(code)?,
            &batch.plan,
            batch.revision,
            &batch.validation,
            &batch.approval,
            &batch.moves,
            &batch.folders,
            &batch
                .folders
                .iter()
                .map(|folder| folder_proofs.get(&folder.path))
                .collect::<Vec<_>>(),
        ))
        .map_err(|_| "invalidRequest")?,
    )
    .into();
    {
        let mut status = task.status.lock().unwrap();
        status.counts.total = batch.moves.len() + blocked;
        status.counts.pending = batch.moves.len();
        status.counts.skipped = blocked;
    }
    if *task.stopped.lock().unwrap() || !lease.live() {
        return Ok(("cancelled", None));
    }
    let admission_lease = lease.clone();
    let admission_task = task.clone();
    let ids = match store
        .admit_checked_execution(
            task.id,
            lease.workspace.clone(),
            task.request,
            &batch,
            auth,
            candidate.map(|value| value.0),
            move || admission_lease.live() && !admission_task.cancelling.load(Ordering::Acquire),
        )
        .await
    {
        Ok(ids) => ids,
        Err(crate::persistence::Error::Busy) => return Err("needsReview"),
        Err(_) if task.cancelling.load(Ordering::Acquire) || !lease.live() => {
            return Ok(("cancelled", None));
        }
        Err(_) => return Err("journalUnavailable"),
    };
    execute_admitted(store, lease, task, batch, folder_proofs, ids).await
}

async fn execute_admitted(
    store: &Store,
    lease: &Lease,
    task: &Task,
    batch: crate::execution::contracts::Batch,
    mut folder_proofs: FolderProofs,
    ids: Vec<i64>,
) -> Result<(&'static str, Option<&'static str>), &'static str> {
    let undo = matches!(task.request.action, Action::Undo { .. });
    {
        let mut status = task.status.lock().unwrap();
        status.run_id = Some(task.id);
        status.phase = "running";
    }
    if lease.invalidate_listing().is_err() {
        store
            .finish_execution(task.id, "cancelled", Some("scopeRevoked"))
            .await
            .map_err(|_| "journalUnavailable")?;
        let mut status = task.status.lock().unwrap();
        status.counts.skipped += status.counts.pending;
        status.counts.pending = 0;
        return Ok(("cancelled", Some("scopeRevoked")));
    }
    let mut interrupted = false;
    let mut cancelled = false;
    let folders = batch
        .folders
        .into_iter()
        .map(|folder| (folder.path.clone(), folder))
        .collect();
    let mut failed_dirs = std::collections::HashSet::new();
    let mut directory_ordinal = ids.len();
    let mut work = ids.into_iter().zip(batch.moves);
    loop {
        let mut chunk = Vec::with_capacity(16);
        for (step, mut item) in work.by_ref().take(16) {
            if task.cancelling.load(Ordering::Acquire) || !lease.live() {
                cancelled = true;
                break;
            }
            let ready = if undo {
                Ok(())
            } else {
                prepare_destination(
                    lease,
                    store,
                    task,
                    &mut item,
                    &folders,
                    &mut folder_proofs,
                    &mut failed_dirs,
                    &mut directory_ordinal,
                )
                .await
            };
            let failure = match ready {
                Ok(()) => None,
                Err("journalUnavailable") => return Err("journalUnavailable"),
                Err(reason) => Some(reason),
            };
            chunk.push((step, item, failure));
            if matches!(
                failure,
                Some("cancelled" | "needsReview" | "unexpectedMutation")
            ) {
                break;
            }
        }
        if chunk.is_empty() {
            break;
        }
        let intents = chunk
            .iter()
            .filter(|(_, _, failure)| failure.is_none())
            .map(|(step, item, _)| (*step, item.from_parents.clone(), item.to_parents.clone()))
            .collect::<Vec<_>>();
        if !intents.is_empty() {
            store
                .arm_moves(intents)
                .await
                .map_err(|_| "journalUnavailable")?;
        }
        interrupted |= chunk
            .iter()
            .any(|(_, _, failure)| matches!(failure, Some("needsReview" | "unexpectedMutation")));
        let mut committed = Vec::with_capacity(chunk.len());
        let mut rows = Vec::with_capacity(chunk.len());
        for (step, item, failure) in chunk {
            let outcome = match failure {
                Some("needsReview" | "unexpectedMutation") => {
                    interrupted = true;
                    Outcome::Skipped("dependencyFailed")
                }
                Some("cancelled") => {
                    cancelled = true;
                    Outcome::Skipped("cancelled")
                }
                Some(reason) => Outcome::Failed(reason),
                None if interrupted || cancelled => Outcome::Skipped(if interrupted {
                    "needsReview"
                } else {
                    "cancelled"
                }),
                None if task.cancelling.load(Ordering::Acquire) || !lease.live() => {
                    cancelled = true;
                    Outcome::Skipped("cancelled")
                }
                None => {
                    if store.write_failed.load(Ordering::Acquire) {
                        return Err("journalUnavailable");
                    }
                    apply_move(lease, &item, task)
                }
            };
            let (state, reason) = match &outcome {
                Outcome::Done(_) => ("done", None),
                Outcome::Skipped("cancelled") => {
                    cancelled = true;
                    ("skipped", Some("cancelled"))
                }
                Outcome::Skipped(reason) => ("skipped", Some(*reason)),
                Outcome::Failed(reason) => {
                    if matches!(*reason, "unsupportedResource" | "filesystemUnavailable") {
                        interrupted = true;
                    }
                    ("failed", Some(*reason))
                }
                Outcome::Review(reason) => {
                    interrupted = true;
                    ("needsReview", Some(*reason))
                }
            };
            rows.push(Row {
                step_id: step,
                from: item.from.clone(),
                to: item.to.clone(),
                state,
                reason,
            });
            committed.push((step, item, outcome));
        }
        store
            .record_moves(committed, false)
            .await
            .map_err(|_| "journalUnavailable")?;
        {
            let mut status = task.status.lock().unwrap();
            for row in rows {
                status.counts.pending -= 1;
                match row.state {
                    "done" => status.counts.completed += 1,
                    "skipped" => status.counts.skipped += 1,
                    "failed" => status.counts.failed += 1,
                    _ => status.counts.needs_review += 1,
                }
                status.rows.push(row);
            }
        }
        if interrupted || cancelled {
            break;
        }
    }
    let (phase, reason) = {
        let status = task.status.lock().unwrap();
        if interrupted {
            ("interrupted", Some("needsReview"))
        } else if cancelled {
            ("cancelled", Some("cancelled"))
        } else if status.counts.failed + status.counts.skipped == 0 {
            ("completed", None)
        } else if status.counts.completed > 0 || status.counts.directories_created > 0 {
            ("partial", None)
        } else {
            ("failed", None)
        }
    };
    store
        .finish_execution(task.id, phase, reason)
        .await
        .map_err(|_| "journalUnavailable")?;
    {
        let mut status = task.status.lock().unwrap();
        status.counts.skipped += status.counts.pending;
        status.counts.pending = 0;
    }
    Ok((phase, reason))
}

fn apply_move(lease: &Lease, item: &Move, task: &Task) -> Outcome {
    if let Err(reason) = current(lease, item, &task.cancelling) {
        return if reason == "cancelled" {
            Outcome::Skipped(reason)
        } else {
            Outcome::Failed(reason)
        };
    }
    let issued = AtomicBool::new(false);
    let result = lease.rename_bound(
        &item.from,
        &item.to,
        &item.object,
        &item.stamp,
        &item.digest,
        &task.cancelling,
        &item.from_parents,
        &item.to_parents,
        || {
            let allowed = !*task.stopped.lock().unwrap();
            issued.store(allowed, Ordering::Release);
            allowed
        },
    );
    if !issued.load(Ordering::Acquire) {
        if result == Err(DeviceError::Cancelled) {
            return if task.cancelling.load(Ordering::Acquire) || !lease.live() {
                Outcome::Skipped("cancelled")
            } else {
                Outcome::Failed("directoryChanged")
            };
        }
        return Outcome::Failed(result.err().map(code).unwrap_or("filesystemUnavailable"));
    }
    let from_absent = || lease.absent_bound(&item.from, &item.from_parents);
    let to_absent = || lease.absent_bound(&item.to, &item.to_parents);
    let drain = AtomicBool::new(false);
    if result.is_ok() {
        return match (
            from_absent(),
            lease.observe_bound(&item.to, &item.to_parents, &drain),
        ) {
            (Ok(true), Ok(Some(proof)))
                if proof.object == item.object
                    && proof.digest == item.digest
                    && crate::device::mutation::stable_stamp(&proof.stamp, &item.stamp)
                    && matches!(from_absent(), Ok(true)) =>
            {
                Outcome::Done(proof)
            }
            _ => Outcome::Review("unexpectedMutation"),
        };
    }
    if source(lease, item, &drain).is_ok() {
        match (result, to_absent()) {
            (Err(DeviceError::TargetOccupied), Ok(false)) => {
                return Outcome::Failed("targetOccupied");
            }
            (Err(error), Ok(true)) => return Outcome::Failed(code(error)),
            _ => {}
        }
    }
    Outcome::Review("needsReview")
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ReconcileAction {
    Inspect,
    CloseUnresolved { step_id: i64 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reconciliation {
    binding: crate::execution::contracts::Binding,
    run_id: Uuid,
    action: ReconcileAction,
}

#[tauri::command]
pub(crate) async fn reconcile_organization_execution(
    window: WebviewWindow,
    request: Reconciliation,
) -> Result<(), &'static str> {
    if window.label() != "main" {
        return Err("scopeInactive");
    }
    if window.state::<Registry>().fenced.load(Ordering::Acquire) {
        return Err("journalUnavailable");
    }
    let store = window
        .state::<Result<Store, crate::persistence::Error>>()
        .as_ref()
        .map_err(|_| "journalUnavailable")?
        .clone();
    let lease = window
        .state::<DeviceState>()
        .mutation_lease(request.binding.scope_id, request.binding.listing_generation)
        .map_err(code)?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_running()
        || window.state::<super::organization::Registry>().is_running()
    {
        return Err("busy");
    }
    if !store
        .execution_belongs(lease.workspace.clone(), request.run_id)
        .await
        .map_err(|_| "journalUnavailable")?
    {
        return Err("scopeInactive");
    }
    let (lease, result) = tauri::async_runtime::spawn_blocking(move || {
        let result = lease.reconcile(&store);
        (lease, result)
    })
    .await
    .map_err(|_| "journalUnavailable")?;
    result.map_err(|_| "journalUnavailable")?;
    if let ReconcileAction::CloseUnresolved { step_id } = request.action {
        let modal = ReviewSlot::acquire().map_err(code)?;
        let (send, receive) = tokio::sync::oneshot::channel();
        window.dialog()
            .message("Leave this unresolved change as it is? The record will retain its uncertain outcome. Movroot will make no filesystem changes.")
            .title("Leave unresolved change as is?").parent(&window)
            .buttons(MessageDialogButtons::OkCancelCustom("Leave as is".into(),"Cancel".into()))
            .show_with_result(move |result| {
                let _modal=modal;
                let _=send.send(matches!(result,MessageDialogResult::Ok)
                    || matches!(result,MessageDialogResult::Custom(label) if label=="Leave as is"));
            });
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(300), receive).await,
            Ok(Ok(true))
        ) {
            return Err("cancelled");
        }
        if !lease.live() {
            return Err("scopeInactive");
        }
        window
            .state::<Result<Store, crate::persistence::Error>>()
            .as_ref()
            .map_err(|_| "journalUnavailable")?
            .close_unresolved_step(lease.workspace.clone(), request.run_id, step_id)
            .await
            .map_err(|_| "needsReview")?;
    }
    lease.invalidate_listing().map_err(code)?;
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) async fn execute_fixture(
    store: &Store,
    lease: &Arc<Lease>,
    id: Uuid,
    request: Request,
) -> Result<&'static str, &'static str> {
    let (outcome, _) = run_fixture(store, lease, id, request).await;
    outcome
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) async fn finalize_fixture(
    store: &Store,
    lease: &Arc<Lease>,
    request: Request,
) -> (Result<&'static str, &'static str>, Vec<Issue>) {
    run_fixture(store, lease, Uuid::new_v4(), request).await
}

#[cfg(all(test, target_os = "macos"))]
async fn run_fixture(
    store: &Store,
    lease: &Arc<Lease>,
    id: Uuid,
    request: Request,
) -> (Result<&'static str, &'static str>, Vec<Issue>) {
    let task = Arc::new(Task {
        id,
        request,
        stopped: Mutex::new(false),
        cancelling: AtomicBool::new(false),
        status: Mutex::new(Status {
            task_id: id,
            run_id: None,
            phase: "checking",
            reason: None,
            counts: Counts::default(),
            cursor: 0,
            high_water: 0,
            rows: Vec::new(),
            issues: Vec::new(),
        }),
    });
    let result = run(store, lease, &task).await.map(|(phase, _)| phase);
    let issues = task.status.lock().unwrap().issues.clone();
    (result, issues)
}
