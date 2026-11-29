use super::policy::{DISPATCH_SLOTS, PREPARE_SLOTS, WORK_SLOTS};
use super::progress::{Binding, Change, Progress};
use super::provider::{Meta, Provider};
use crate::device::resources::background_read;
use crate::{
    device::{CatalogResource, DeviceError, DeviceState, analysis::ImageMode},
    inference::{State, file},
    persistence::{
        Store,
        runs::{Candidate, Reservation, Run, RunEnd, RunFile},
    },
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use tokio::{
    sync::{Notify, Semaphore, oneshot},
    task::JoinSet,
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Registry(Mutex<(Option<Arc<Active>>, Option<(Uuid, u32, [u8; 32])>)>);

pub(crate) struct Active {
    pub binding: Binding,
    pub cancelled: Arc<AtomicBool>,
    admissions_closed: AtomicBool,
    changed: Notify,
    settled: Notify,
    data: Mutex<Data>,
}

struct Data {
    phase: &'static str,
    reason: Option<&'static str>,
    approval: Option<oneshot::Sender<bool>>,
    reviewing: bool,
    review_deadline: Option<Instant>,
    message: String,
    progress: Progress,
    candidates: BTreeMap<Uuid, Pending>,
    finished_at: Option<Instant>,
    last_change: Instant,
    last_usage: Option<Instant>,
}

struct Pending {
    value: Value,
    verdict: Option<oneshot::Sender<bool>>,
    delivered: bool,
    staged_at: Instant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Packet {
    binding: Binding,
    phase: &'static str,
    reason: Option<&'static str>,
    cursor: u32,
    high_water: u32,
    counts: BTreeMap<&'static str, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::persistence::runs::UsageSummary>,
    final_sequence: Option<u32>,
    rows: Vec<Change>,
    candidates: Vec<Receipt>,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    receipt: Uuid,
    value: Value,
}

impl Registry {
    pub fn register(
        &self,
        binding: Binding,
        request: u32,
        hash: [u8; 32],
    ) -> Result<(Arc<Active>, bool), DeviceError> {
        let mut registry = self.0.lock().unwrap();
        if let Some((session, previous, fingerprint)) = registry.1
            && session == binding.session_id
            && request <= previous
        {
            if request == previous && hash == fingerprint {
                let active = registry.0.as_ref().ok_or(DeviceError::ScopeInactive)?;
                return Ok((active.clone(), false));
            }
            return Err(DeviceError::InvalidRequest);
        }
        if registry
            .0
            .as_ref()
            .is_some_and(|run| run.data.lock().unwrap().finished_at.is_none())
        {
            return Err(DeviceError::Busy);
        }
        let active = Arc::new(Active {
            binding,
            cancelled: Arc::new(AtomicBool::new(false)),
            admissions_closed: AtomicBool::new(false),
            changed: Notify::new(),
            settled: Notify::new(),
            data: Mutex::new(Data {
                phase: "preflight",
                reason: None,
                approval: None,
                reviewing: false,
                review_deadline: None,
                message: String::new(),
                progress: Progress::default(),
                candidates: BTreeMap::new(),
                finished_at: None,
                last_change: Instant::now(),
                last_usage: None,
            }),
        });
        registry.1 = Some((binding.session_id, request, hash));
        registry.0 = Some(active.clone());
        Ok((active, true))
    }

    pub fn get(&self, binding: Binding) -> Result<Arc<Active>, DeviceError> {
        let registry = self.0.lock().unwrap();
        registry
            .0
            .as_ref()
            .filter(|run| {
                run.binding == binding
                    && run
                        .data
                        .lock()
                        .unwrap()
                        .finished_at
                        .is_none_or(|at| at.elapsed() < Duration::from_secs(120))
            })
            .cloned()
            .ok_or(DeviceError::ScopeInactive)
    }

    pub fn is_running(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .0
            .as_ref()
            .is_some_and(|run| run.data.lock().unwrap().finished_at.is_none())
    }

    pub async fn drain_scope(&self, scope: Uuid) {
        let active = self.0.lock().unwrap().0.clone();
        if let Some(active) = active.filter(|active| active.binding.scope_id == scope) {
            active.stop("revoked");
            loop {
                let notified = active.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if active.data.lock().unwrap().finished_at.is_some() {
                    break;
                }
                notified.await;
            }
        }
    }

    pub fn revoke(&self, scope: Option<Uuid>) {
        if let Some(run) = self.0.lock().unwrap().0.as_ref()
            && scope.is_none_or(|scope| scope == run.binding.scope_id)
        {
            run.stop("revoked");
        }
    }
}

impl Active {
    pub fn stop(&self, reason: &'static str) {
        let mut data = self.data.lock().unwrap();
        if data.finished_at.is_none() {
            data.reason.get_or_insert(reason);
            self.cancelled.store(true, Ordering::Release);
            self.admissions_closed.store(true, Ordering::Release);
            self.changed.notify_waiters();
        }
    }

    fn stop_admissions(&self, reason: &'static str) {
        let mut data = self.data.lock().unwrap();
        data.reason.get_or_insert(reason);
        self.admissions_closed.store(true, Ordering::Release);
        self.changed.notify_waiters();
        self.settled.notify_waiters();
    }

    fn record(&self, row: Change) {
        let mut data = self.data.lock().unwrap();
        data.last_change = Instant::now();
        data.progress.record(row);
    }

    fn finish(&self, reason: Option<&'static str>) {
        let mut data = self.data.lock().unwrap();
        data.phase = "terminal";
        data.reason = data.reason.or(reason);
        data.finished_at = Some(Instant::now());
        data.approval = None;
        self.changed.notify_waiters();
    }

    pub fn begin_review(&self) -> Result<String, DeviceError> {
        let mut data = self.data.lock().unwrap();
        if data.phase != "awaitingConsent"
            || data.reviewing
            || self.cancelled.load(Ordering::Acquire)
        {
            return Err(DeviceError::PermissionDenied);
        }
        data.reviewing = true;
        data.review_deadline = Some(Instant::now() + Duration::from_secs(120));
        self.changed.notify_waiters();
        Ok(data.message.clone())
    }

    pub fn approve(&self, accepted: bool) -> bool {
        let mut data = self.data.lock().unwrap();
        if !data.reviewing
            || data
                .review_deadline
                .is_some_and(|deadline| deadline <= Instant::now())
            || self.cancelled.load(Ordering::Acquire)
        {
            return false;
        }
        data.approval
            .take()
            .is_some_and(|sender| sender.send(accepted).is_ok())
            && accepted
    }

    pub fn verdict(&self, receipt: Uuid, accepted: bool) -> bool {
        self.data
            .lock()
            .unwrap()
            .candidates
            .get_mut(&receipt)
            .filter(|p| p.delivered)
            .and_then(|p| p.verdict.take())
            .is_some_and(|tx| tx.send(accepted).is_ok())
    }

    pub fn claim_usage_sample(&self) -> bool {
        let mut data = self.data.lock().unwrap();
        if data
            .last_usage
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return false;
        }
        data.last_usage = Some(Instant::now());
        true
    }

    pub fn updates(&self, after: u32) -> Packet {
        let mut data = self.data.lock().unwrap();
        let mut remaining = 512 * 1024 - 1024;
        let mut candidates = Vec::new();
        let mut oldest = data.candidates.iter_mut().collect::<Vec<_>>();
        oldest.sort_unstable_by_key(|(_, pending)| pending.staged_at);
        for (&id, pending) in oldest {
            if pending.verdict.is_some() {
                let bytes = serde_json::to_vec(&pending.value)
                    .expect("JSON value")
                    .len()
                    + 128;
                if bytes + 8192 > remaining {
                    break;
                }
                pending.delivered = true;
                remaining -= bytes;
                candidates.push(Receipt {
                    receipt: id,
                    value: pending.value.clone(),
                });
            }
        }
        let (rows, cursor) = data.progress.page(after, remaining);
        Packet {
            binding: self.binding,
            phase: data.phase,
            reason: data.reason,
            cursor,
            high_water: data.progress.high_water(),
            counts: data.progress.counts(),
            usage: None,
            rows,
            candidates,
            final_sequence: data.finished_at.map(|_| data.progress.high_water()),
        }
    }

    async fn await_verdict(
        &self,
        id: Uuid,
        receipt: Uuid,
        value: Value,
    ) -> Result<bool, &'static str> {
        let (verdict, receive) = oneshot::channel();
        self.data.lock().unwrap().candidates.insert(
            receipt,
            Pending {
                value,
                verdict: Some(verdict),
                delivered: false,
                staged_at: Instant::now(),
            },
        );
        self.record(Change::new(id, "awaitingValidation"));
        let verdict = tokio::select! {
            _ = self.stopped() => Err("cancelled"),
            result = tokio::time::timeout(Duration::from_secs(30), receive) => result.ok().and_then(Result::ok).ok_or("validationTimeout"),
        };
        self.data.lock().unwrap().candidates.remove(&receipt);
        verdict
    }

    async fn stopped(&self) {
        self.wait_stop(&self.cancelled).await
    }

    async fn wait_stop(&self, flag: &AtomicBool) {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if flag.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }

    fn admit<T>(&self, context: &Context, action: impl FnOnce() -> T) -> Result<T, DeviceError> {
        context.device.with_listing(
            self.binding.scope_id,
            self.binding.listing_generation,
            || {
                let _fence = self.data.lock().unwrap();
                if self.cancelled.load(Ordering::Acquire)
                    || !context.inference.matches_session(self.binding.session_id)
                {
                    return Err(DeviceError::Cancelled);
                }
                Ok(action())
            },
        )?
    }
}

#[derive(Clone)]
struct Context {
    device: DeviceState,
    inference: State,
    provider: Arc<dyn Provider>,
    resolve_key: fn() -> Result<String, crate::inference::Failure>,
}

struct Item {
    source: CatalogResource,
    digest: [u8; 32],
    ledger: RunFile,
    entry: Value,
    retry: bool,
}

pub(crate) async fn coordinate(
    window: WebviewWindow,
    active: Arc<Active>,
    store: Store,
    label: String,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
) {
    let context = Context {
        device: window.state::<DeviceState>().inner().clone(),
        inference: window.state::<State>().inner().clone(),
        provider: Arc::new(Meta(window.state::<reqwest::Client>().inner().clone())),
        resolve_key: super::resolve_file_key,
    };
    run(
        context, active, store, label, sources, mode, budget, parent, retry_ids,
    )
    .await;
}

async fn run(
    context: Context,
    active: Arc<Active>,
    store: Store,
    label: String,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
) {
    let watchdog = tauri::async_runtime::spawn({
        let active = active.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let idle = {
                    let data = active.data.lock().unwrap();
                    if data.finished_at.is_some() {
                        return;
                    }
                    matches!(data.phase, "running" | "draining")
                        && data.last_change.elapsed() > Duration::from_secs(15 * 60)
                };
                if idle {
                    active.stop("inactivityTimeout");
                    return;
                }
            }
        }
    });
    let result = coordinate_inner(
        &context, &active, &store, label, sources, mode, budget, parent, retry_ids,
    )
    .await;
    watchdog.abort();
    active.finish(result.err());
}

async fn coordinate_inner(
    context: &Context,
    active: &Arc<Active>,
    store: &Store,
    label: String,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
) -> Result<(), &'static str> {
    let selected = sources.len();
    let mut items = Vec::new();
    let mut reused = Vec::new();
    let mut excluded = Vec::new();
    let ordinals: std::collections::HashMap<_, _> = sources
        .iter()
        .enumerate()
        .map(|(ordinal, source)| (source.file_id(), ordinal))
        .collect();
    let mut retries = 0;
    let mut original_images = (0usize, 0u64);
    let mut original_pdfs = (0usize, 0u64);
    let members = if let Some(parent) = parent {
        let workspace = sources.first().ok_or("resourceChanged")?.workspace.clone();
        Some(
            store
                .continuation(parent, workspace)
                .await
                .map_err(|_| "persistenceUnavailable")?
                .into_iter()
                .map(|member| (member.object.clone(), member))
                .collect::<std::collections::HashMap<_, _>>(),
        )
    } else {
        None
    };
    for group in sources.chunks(128) {
        active.admit(context, || ()).map_err(|_| "revoked")?;
        let versions = store
            .versions_for_analysis(
                group[0].workspace.clone(),
                group
                    .iter()
                    .map(|source| (source.object.clone(), source.stamp.clone()))
                    .collect(),
            )
            .await
            .map_err(|_| "persistenceUnavailable")?;
        for (pair, versions) in group
            .chunks(PREPARE_SLOTS)
            .zip(versions.chunks(PREPARE_SLOTS))
        {
            active.admit(context, || ()).map_err(|_| "revoked")?;
            let mut handles = Vec::with_capacity(pair.len());
            for source in pair {
                let worker = source.clone();
                let cancelled = active.cancelled.clone();
                handles.push(tauri::async_runtime::spawn(async move {
                    let read = background_read()
                        .await
                        .map_err(|_| DeviceError::Unavailable)?;
                    tauri::async_runtime::spawn_blocking(move || {
                        let _read = read;
                        worker.prepare_for_run(mode, &cancelled)
                    })
                    .await
                    .map_err(|_| DeviceError::Unavailable)?
                }));
            }
            let mut prepared = Vec::with_capacity(pair.len());
            for handle in handles {
                prepared.push(handle.await.unwrap_or(Err(DeviceError::Unavailable)));
            }
            for ((source, version), prepared) in pair
                .iter()
                .cloned()
                .zip(versions.iter().cloned())
                .zip(prepared)
            {
                let id = source.file_id();
                let ordinal = ordinals[&id];
                let mut row = Change::new(id, "ready");
                match (version, prepared) {
                    (Some(version), Ok((prepared, digest))) => {
                        let representation = match prepared.coverage {
                            crate::device::analysis::AnalysisCoverage::Image { .. } => {
                                "preparedImage"
                            }
                            crate::device::analysis::AnalysisCoverage::Original {
                                dimensions: Some(_),
                                ..
                            } => "originalImage",
                            crate::device::analysis::AnalysisCoverage::Original {
                                dimensions: None,
                                ..
                            } => "standard",
                            _ => "standard",
                        };
                        if members.as_ref().is_some_and(|members| {
                            members.get(&source.object).is_none_or(|member| {
                                member.stamp != source.stamp
                                    || member.digest.as_deref() != Some(digest.as_slice())
                                    || member.representation != representation
                            })
                        }) {
                            row.state = "excluded";
                            row.entry = Some(
                                json!({"fileId":id,"name":source.name(),"extension":source.extension(),
                        "status":"excluded","error":DeviceError::ResourceChanged}),
                            );
                            active.record(row);
                            continue;
                        }
                        let entry = json!({"fileId":id,"name":source.name(),"extension":source.extension(),
                    "status":"ready","format":prepared.format,"coverage":prepared.coverage});
                        row.entry = Some(entry.clone());
                        let cached = store
                            .lookup(crate::persistence::results::Lookup {
                                workspace: source.workspace.clone(),
                                object: source.object.clone(),
                                stamp: source.stamp.clone(),
                                image_representation: representation,
                                provider: file::PROVIDER,
                                model: &file::CONFIG.model,
                                schema: &file::CONFIG.name,
                                pipeline: file::CONFIG.pipeline_revision,
                                receipt: None,
                            })
                            .await
                            .map_err(|_| "persistenceUnavailable")?;
                        if let Some(cached) = cached.filter(|cached| {
                            cached.digest == digest
                                && cached.format == prepared.format
                                && file::validate_semantic(&cached.result).is_some()
                        }) {
                            if !cached.published {
                                let accepted = active
                                    .await_verdict(id, cached.receipt, cached.result.clone())
                                    .await?;
                                let read = background_read().await.map_err(|_| "unavailable")?;
                                let verify = source.clone();
                                let fresh = tauri::async_runtime::spawn_blocking(move || {
                                    let _read = read;
                                    verify.digest().ok()
                                })
                                .await
                                .map_err(|_| "unavailable")?;
                                if fresh != Some(digest) {
                                    row.state = "failed";
                                    row.error = Some("resourceChanged");
                                    active.record(row);
                                    continue;
                                }
                                let validator = active.clone();
                                let proof_context = context.clone();
                                let saved = store
                                    .publish_checked(
                                        cached.receipt,
                                        cached.version,
                                        accepted,
                                        None,
                                        move || validator.admit(&proof_context, || ()).is_ok(),
                                    )
                                    .await
                                    .map_err(|_| "persistenceUnavailable")?;
                                if !accepted || !saved {
                                    row.state = "failed";
                                    row.error = Some(if saved {
                                        "schemaMismatch"
                                    } else {
                                        "resourceChanged"
                                    });
                                    active.record(row);
                                    continue;
                                }
                            }
                            reused.push(RunFile {
                                version,
                                representation,
                                digest,
                                reused: Some(cached.receipt),
                                ordinal: Some(ordinal),
                                excluded: None,
                            });
                            row.state = "reused";
                            row.receipt = Some(cached.receipt);
                            row.result = Some(super::progress::project(cached.result));
                        } else {
                            let retry = store
                                .requires_retry(version.clone(), digest, representation)
                                .await
                                .map_err(|_| "persistenceUnavailable")?;
                            if retry && !retry_ids.contains(&id) {
                                row.state = "failed";
                                row.error = Some("retryRequired");
                                excluded.push(RunFile {
                                    version,
                                    representation,
                                    digest,
                                    reused: None,
                                    ordinal: Some(ordinal),
                                    excluded: Some("retryRequired"),
                                });
                            } else {
                                retries += usize::from(retry);
                                if let crate::device::analysis::AnalysisCoverage::Original {
                                    source_bytes,
                                    dimensions,
                                } = prepared.coverage
                                {
                                    let (count, bytes) = if dimensions.is_some() {
                                        &mut original_images
                                    } else {
                                        &mut original_pdfs
                                    };
                                    *count += 1;
                                    *bytes += source_bytes as u64;
                                }

                                items.push(Item {
                                    source,
                                    digest,
                                    ledger: RunFile {
                                        version,
                                        representation,
                                        digest,
                                        reused: None,
                                        ordinal: Some(ordinal),
                                        excluded: None,
                                    },
                                    entry,
                                    retry,
                                });
                            }
                        }
                    }
                    (version, prepared) => {
                        if let Some(version) = version {
                            excluded.push(RunFile {
                                version,
                                representation: "standard",
                                digest: [0; 32],
                                reused: None,
                                ordinal: Some(ordinal),
                                excluded: Some("excluded"),
                            });
                        }
                        row.state = "excluded";
                        row.entry = Some(
                            json!({"fileId":id,"name":source.name(),"extension":source.extension(),
                    "status":"excluded","error":prepared.err().unwrap_or(DeviceError::ResourceChanged)}),
                        );
                    }
                }
                active.record(row);
            }
        }
    }
    let workspace = context
        .device
        .catalog_workspace(&active.binding.scope_id.to_string())
        .map_err(|_| "revoked")?;
    if items.is_empty() {
        if reused.is_empty() && excluded.is_empty() {
            return Ok(());
        }
        store
            .begin_run_bound(run_record(
                active,
                store,
                workspace,
                mode,
                budget,
                parent,
                reused.into_iter().chain(excluded).collect(),
            ))
            .await
            .map_err(|_| "persistenceUnavailable")?;
        return store
            .close_run(active.binding.run_id, RunEnd::Finished)
            .await
            .map_err(|_| "persistenceUnavailable");
    }
    let inference = &context.inference;
    let _credential = inference
        .begin_file_run(active.binding.session_id)
        .map_err(|failure| failure.code)?;
    let key = tauri::async_runtime::spawn_blocking(context.resolve_key)
        .await
        .map_err(|_| "credentialStore")?
        .map_err(|failure| failure.code)?;
    let usage = serde_json::to_value(
        store
            .usage_summary()
            .await
            .map_err(|_| "persistenceUnavailable")?,
    )
    .map_err(|_| "persistenceUnavailable")?;
    let (send, receive) = oneshot::channel();
    {
        let mut data = active.data.lock().unwrap();
        data.phase = "awaitingConsent";
        data.approval = Some(send);
        data.message = format!(
            "Send up to {} of {selected} selected files from {label} to Meta Model API? {} files were excluded and {} were reused locally. Standard submissions use locally re-encoded images or normalized text (sometimes excerpts). Estimated new spend is ${:.3}. The local admission threshold is ${:.3} and includes existing estimated spend and reserves. {retries} files are explicitly approved retries that may incur another charge. Original images: {} ({} bytes), which may include location metadata. Original PDFs: {} ({} bytes), which may include hidden content and metadata. Page coverage is uncertain. Processing may incur API charges. Existing estimated spend and holds: ${:.3}.",
            items.len(),
            selected - items.len() - reused.len(),
            reused.len(),
            items.len() as f64 * 0.00035,
            budget as f64 / 1e9,
            original_images.0,
            original_images.1,
            original_pdfs.0,
            original_pdfs.1,
            ["estimated", "reserved", "inFlight"]
                .iter()
                .filter_map(|field| usage[*field].as_i64())
                .map(|value| value as f64 / 1e9)
                .sum::<f64>(),
        );
    }
    tokio::pin!(receive);
    let initial_deadline = Instant::now() + Duration::from_secs(120);
    let accepted = loop {
        let changed = active.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if active.cancelled.load(Ordering::Acquire) {
            break false;
        }
        let deadline = active
            .data
            .lock()
            .unwrap()
            .review_deadline
            .unwrap_or(initial_deadline);
        tokio::select! {
            result = &mut receive => break matches!(result, Ok(true)),
            _ = changed => {},
            _ = tokio::time::sleep(deadline.saturating_duration_since(Instant::now())) => break false,
        }
    };
    if !accepted {
        return Err("declined");
    }
    active.admit(context, || ()).map_err(|_| "revoked")?;
    active.data.lock().unwrap().phase = "initializing";
    let paid_ids: Vec<_> = items.iter().map(|item| item.source.file_id()).collect();
    let paid = items.len();
    let files = items
        .iter()
        .map(|item| item.ledger.clone())
        .chain(reused)
        .chain(excluded)
        .collect();
    let run_items = store
        .begin_run_bound(run_record(
            active, store, workspace, mode, budget, parent, files,
        ))
        .await
        .map_err(|_| "persistenceUnavailable")?;
    debug_assert!(run_items.len() >= paid);
    active.data.lock().unwrap().phase = "running";
    let key = Arc::new(key);
    let preparation = Arc::new(Semaphore::new(PREPARE_SLOTS));
    let encoders = Arc::new(Semaphore::new(1));
    let http = Arc::new(Semaphore::new(DISPATCH_SLOTS));
    let pre_send = Arc::new(Semaphore::new(1));
    let database = Arc::new(Semaphore::new(1));
    let (started, panicked) = schedule(
        items.into_iter().zip(run_items),
        WORK_SLOTS,
        || active.admissions_closed.load(Ordering::Acquire),
        |(mut item, (ledger, version))| {
            item.ledger.version = version;
            let job = Job {
                context: context.clone(),
                active: active.clone(),
                store: store.clone(),
                item,
                ledger,
                mode,
                key: key.clone(),
                preparation: preparation.clone(),
                encoders: encoders.clone(),
                http: http.clone(),
                pre_send: pre_send.clone(),
                database: database.clone(),
            };
            async move {
                let mut row = Change::new(job.item.source.file_id(), "failed");
                match job.perform(&mut row.metrics).await {
                    Ok((receipt, result)) => {
                        row.state = "succeeded";
                        row.receipt = Some(receipt);
                        row.result = Some(super::progress::project(result));
                    }
                    Err(reason) => {
                        if matches!(
                            reason,
                            "persistenceUnavailable"
                                | "validationTimeout"
                                | "authentication"
                                | "accessDenied"
                        ) {
                            if reason == "persistenceUnavailable" {
                                job.active.stop(reason);
                            } else {
                                job.active.stop_admissions(reason);
                            }
                        }
                        if !matches!(reason, "cancelled" | "persistenceUnavailable")
                            && job.store.fail_queued(job.ledger, reason).await.is_err()
                        {
                            job.active.stop("persistenceUnavailable");
                        }
                        row.error = Some(reason);
                    }
                }
                job.active.record(row);
            }
        },
        || active.data.lock().unwrap().phase = "draining",
        || active.stop("persistenceUnavailable"),
    )
    .await;
    debug_assert!(!panicked || active.admissions_closed.load(Ordering::Acquire));
    let reason = active.data.lock().unwrap().reason;
    for &id in &paid_ids[started..] {
        active.record(Change::new(
            id,
            if reason == Some("cancelled") {
                "cancelled"
            } else {
                "skipped"
            },
        ));
    }
    let end = match reason {
        Some(reason @ ("revoked" | "persistenceUnavailable")) => RunEnd::Interrupted(reason),
        Some("cancelled") => RunEnd::Cancelled,
        Some(reason) => RunEnd::Stopped(reason),
        None => RunEnd::Finished,
    };
    store
        .close_run(active.binding.run_id, end)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    Ok(())
}

async fn schedule<T, F>(
    items: impl IntoIterator<Item = T>,
    limit: usize,
    stopped: impl Fn() -> bool,
    job: impl Fn(T) -> F,
    draining: impl FnOnce(),
    on_panic: impl Fn(),
) -> (usize, bool)
where
    F: Future<Output = ()> + Send + 'static,
{
    let mut work = JoinSet::new();
    let mut started = 0;
    let mut panicked = false;
    for item in items {
        if stopped() {
            break;
        }
        if work.len() >= limit && matches!(work.join_next().await, Some(Err(_))) {
            panicked = true;
            on_panic();
            break;
        }
        if stopped() {
            break;
        }
        started += 1;
        work.spawn(job(item));
    }
    draining();
    while let Some(result) = work.join_next().await {
        if result.is_err() {
            panicked = true;
            on_panic();
        }
    }
    (started, panicked)
}

fn run_record(
    active: &Active,
    store: &Store,
    workspace: String,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    files: Vec<RunFile>,
) -> Run {
    Run {
        id: active.binding.run_id,
        workspace,
        process: store.process,
        provider: file::PROVIDER,
        model: file::CONFIG.model.clone(),
        schema: file::CONFIG.name.clone(),
        pipeline: file::CONFIG.pipeline_revision,
        budget,
        image_mode: if mode == ImageMode::Original {
            "original"
        } else {
            "prepared"
        },
        parent,
        files,
    }
}

struct Job {
    context: Context,
    active: Arc<Active>,
    store: Store,
    item: Item,
    ledger: Uuid,
    mode: ImageMode,
    key: Arc<String>,
    preparation: Arc<Semaphore>,
    encoders: Arc<Semaphore>,
    http: Arc<Semaphore>,
    pre_send: Arc<Semaphore>,
    database: Arc<Semaphore>,
}

impl Job {
    async fn perform(&self, metrics: &mut Option<Value>) -> Result<(Uuid, Value), &'static str> {
        let id = self.item.source.file_id();
        let read = self
            .preparation
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "unavailable")?;
        let global_read = background_read().await.map_err(|_| "unavailable")?;
        let worker = self.item.source.clone();
        let cancelled = self.active.cancelled.clone();
        let mode = self.mode;
        let (prepared, digest) = tauri::async_runtime::spawn_blocking(move || {
            let _read = (read, global_read);
            worker.prepare_for_run(mode, &cancelled)
        })
        .await
        .map_err(|_| "unavailable")?
        .map_err(|_| "resourceChanged")?;
        if digest != self.item.digest {
            self.store
                .record_changed_digest(
                    self.item.ledger.version.clone(),
                    digest,
                    self.item.source.cancelled.clone(),
                )
                .await
                .map_err(|_| "persistenceUnavailable")?;
            return Err("resourceChanged");
        }
        if self.item.entry["format"] != prepared.format {
            return Err("resourceChanged");
        }
        let reserve = if prepared.format == "pdf" {
            super::POLICY.pdf_reserve
        } else {
            super::POLICY.reserve
        };
        let format = prepared.format;
        let coverage =
            serde_json::to_string(&prepared.coverage).map_err(|_| "persistenceUnavailable")?;
        self.active
            .admit(&self.context, || ())
            .map_err(|_| "cancelled")?;
        if self.active.admissions_closed.load(Ordering::Acquire) {
            return Err("cancelled");
        }
        let delay = self.context.inference.file_send_delay();
        if delay > Duration::from_secs(300) {
            self.active.stop_admissions("rateLimited");
            return Err("rateLimited");
        }
        tokio::select! {
            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
            _ = tokio::time::sleep(delay) => {},
        }
        let (attempt, dispatch, lane) = loop {
            let settled = self.active.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            let dispatch = self.http.acquire().await.map_err(|_| "unavailable")?;
            let lane = self.pre_send.acquire().await.map_err(|_| "unavailable")?;
            self.active
                .admit(&self.context, || ())
                .map_err(|_| "cancelled")?;
            if self.active.admissions_closed.load(Ordering::Acquire) {
                return Err("cancelled");
            }
            let database = self
                .database
                .acquire()
                .await
                .map_err(|_| "persistenceUnavailable")?;
            let reservation = self
                .store
                .reserve_scheduled(
                    self.ledger,
                    reserve,
                    &file::PRICING.checked_on,
                    self.item.retry,
                )
                .await
                .map_err(|_| "persistenceUnavailable")?;
            drop(database);
            match reservation {
                Reservation::Reserved(id) => break (id, dispatch, lane),
                Reservation::BudgetExceeded => return Err("budgetExceeded"),
                Reservation::Unavailable => return Err("unavailable"),
                Reservation::WaitForSettlement => {
                    drop(lane);
                    drop(dispatch);
                    tokio::select! {
                        _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
                        _ = settled => {},
                    }
                }
            }
        };
        // Reservation can wait for earlier replies. Recheck the exact source afterward.
        let admitted = async {
        let encode = self
            .encoders
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "unavailable")?;
        let provider = self.context.provider.clone();
        let body = tauri::async_runtime::spawn_blocking(move || {
            let _encode = encode;
            provider.encode(&prepared)
        })
        .await
        .map_err(|_| "unavailable")?
        .map_err(|failure| failure.code)?;
            let read = background_read().await.map_err(|_| "unavailable")?;
            let source = self.item.source.clone();
            let fresh = tauri::async_runtime::spawn_blocking(move || {
                let _read = read;
                source.digest().ok()
            })
            .await
            .map_err(|_| "unavailable")?;
            if fresh != Some(digest) {
                return Err("resourceChanged");
            }
            let database = self.database.acquire().await.map_err(|_| "persistenceUnavailable")?;
            if !self.store.mark_possible_send(attempt)
                .await
                .map_err(|_| "persistenceUnavailable")?
            {
                return Err("persistenceUnavailable");
            }
            drop(database);
            loop {
                let wait = self.active.settled.notified();
                tokio::pin!(wait);
                wait.as_mut().enable();
                let decision = self.active.admit(&self.context, || {
                    if self.active.admissions_closed.load(Ordering::Acquire) {
                        return Err(crate::inference::Failure::new("cancelled"));
                    }
                    self.context.inference.claim_file_send(self.active.binding.session_id)
                }).map_err(|_| "cancelled")?;
                match decision {
                    Ok(()) => return Ok(body),
                    Err(error) if matches!(error.code, "busy" | "rateLimited") => {
                        let delay = self.context.inference.file_send_delay();
                        if delay > Duration::from_secs(300) {
                            self.active.stop_admissions("rateLimited");
                            return Err("rateLimited");
                        }
                        let timer = async {
                            if delay.is_zero() { tokio::time::sleep(Duration::from_millis(5)).await; }
                            else { tokio::time::sleep(delay).await; }
                        };
                        tokio::select! {
                            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
                            _ = wait => {},
                            _ = timer => {},
                        }
                        let read = background_read().await.map_err(|_| "unavailable")?;
                        let source = self.item.source.clone();
                        let fresh = tauri::async_runtime::spawn_blocking(move || {
                            let _read = read;
                            source.digest().ok()
                        }).await.map_err(|_| "unavailable")?;
                        if fresh != Some(digest) { return Err("resourceChanged"); }
                    }
                    Err(error) => return Err(error.code),
                }
            }
        }
        .await;
        drop(lane);
        let body = match admitted {
            Ok(body) => body,
            Err(code) => {
                let _database = self
                    .database
                    .acquire()
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                let settlement = self
                    .store
                    .settle(attempt, false, Some(code), None, None)
                    .await;
                self.active.settled.notify_waiters();
                settlement.map_err(|_| "persistenceUnavailable")?;
                return Err(code);
            }
        };
        self.active.record(Change::new(id, "dispatching"));
        let transport_started = Instant::now();
        let outcome = tokio::select! {
            biased;
            reply = self.context.provider.send(&self.key, body) => Some(reply),
            _ = self.active.stopped() => None,
        };
        let (failure, usage, result, status, hint) = match outcome {
            Some(outcome) => (
                outcome.failure.map(|failure| failure.code),
                outcome.usage,
                outcome.semantic,
                outcome.status,
                outcome.cooldown,
            ),
            None => (Some("cancelled"), None, None, None, None),
        };
        if self
            .context
            .inference
            .finish_file_send(status, failure, hint)
        {
            self.active.stop_admissions(if status == Some(429) {
                "rateLimited"
            } else {
                "providerUnavailable"
            });
        }
        let mut observed = json!({
            "provider": "Meta Model API", "model": file::CONFIG.model,
            "elapsedMs": transport_started.elapsed().as_millis(),
        });
        if let Some(status) = status {
            observed["diagnostics"] =
                json!({"httpStatus": status, "schemaVersion": file::CONFIG.name});
        }
        if let Some(usage) = &usage {
            let mut tokens = json!({"inputTokens": usage.input, "outputTokens": usage.output});
            if let Some(cached) = usage.cached {
                tokens["cachedInputTokens"] = json!(cached);
            }
            if let Some(reasoning) = usage.reasoning {
                tokens["reasoningTokens"] = json!(reasoning);
            }
            observed["usage"] = tokens;
            observed["cost"] = json!({"currency": "USD", "nanodollars": usage.cost, "upperEstimate": usage.upper_estimate});
        }
        *metrics = Some(observed);
        let candidate = result.clone().map(|semantic| Candidate {
            semantic,
            format,
            coverage,
        });
        let database = self
            .database
            .acquire()
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let settled = self
            .store
            .settle(attempt, true, failure, usage, candidate)
            .await;
        drop(database);
        self.active.settled.notify_waiters();
        let receipt = settled
            .map_err(|_| "persistenceUnavailable")?
            .ok_or(failure.unwrap_or("unavailable"))?;
        drop(dispatch);
        let result = result.ok_or("schemaMismatch")?;
        let accepted = self
            .active
            .await_verdict(id, receipt, result.clone())
            .await?;
        let read = background_read().await.map_err(|_| "unavailable")?;
        let source = self.item.source.clone();
        let fresh = tauri::async_runtime::spawn_blocking(move || {
            let _read = read;
            source.digest().ok()
        })
        .await
        .map_err(|_| "unavailable")?;
        if fresh != Some(digest) {
            return Err("resourceChanged");
        }
        self.active
            .admit(&self.context, || ())
            .map_err(|_| "cancelled")?;
        let active = self.active.clone();
        let context = self.context.clone();
        let _database = self
            .database
            .acquire()
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let saved = self
            .store
            .publish_checked(
                receipt,
                self.item.ledger.version.clone(),
                accepted,
                Some(self.ledger),
                move || active.admit(&context, || ()).is_ok(),
            )
            .await
            .map_err(|_| "persistenceUnavailable")?;
        if !saved {
            return Err("resourceChanged");
        }
        if !accepted {
            return Err("schemaMismatch");
        }
        Ok((receipt, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn scoped_run_reaches_history_only_after_the_staged_receipt_is_accepted() {
        use crate::{
            device::analysis::PreparedFile,
            inference::Failure,
            persistence::{history::HistoryQuery, results::Lookup},
        };
        use std::pin::Pin;

        struct Fake {
            sent: Arc<AtomicBool>,
            semantic: Value,
        }
        impl Provider for Fake {
            fn encode(&self, prepared: &PreparedFile) -> Result<String, Failure> {
                file::request(prepared)
            }
            fn send<'a>(
                &'a self,
                key: &'a str,
                body: String,
            ) -> Pin<Box<dyn Future<Output = super::super::provider::Outcome> + Send + 'a>>
            {
                Box::pin(async move {
                    assert_eq!(key, "fixture");
                    assert!(body.contains("Scoped fixture"));
                    assert!(!self.sent.swap(true, Ordering::AcqRel));
                    super::super::provider::Outcome {
                        failure: None,
                        usage: Some(crate::persistence::runs::Usage {
                            input: 200,
                            output: 40,
                            cached: None,
                            reasoning: None,
                            cost: 40_000,
                            upper_estimate: true,
                        }),
                        semantic: Some(self.semantic.clone()),
                        status: Some(200),
                        cooldown: None,
                    }
                })
            }
        }

        tauri::async_runtime::block_on(async {
            #[cfg(target_os = "macos")]
            let base = std::path::PathBuf::from("/private/tmp");
            #[cfg(windows)]
            let base = std::env::temp_dir();
            let base = base.join(format!("movroot-native-run-{}", Uuid::new_v4()));
            let folder = base.join("scope");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("sample.txt"), "Scoped fixture").unwrap();
            let device = DeviceState::default();
            device.page_ready();
            let selected = device
                .finish_picker(device.begin_picker().unwrap(), Some(folder))
                .unwrap();
            let scope = serde_json::to_value(selected).unwrap()["scope"]["scopeId"]
                .as_str()
                .unwrap()
                .to_owned();
            let work = device.start(&scope, 1, None).unwrap().unwrap();
            let store = Store::start(&base.join("store")).unwrap();
            let scan_device = device.clone();
            let scan_store = store.clone();
            let listing = tauri::async_runtime::spawn_blocking(move || {
                scan_device.discover_and_reconcile(work, Some(&Ok(scan_store)))
            })
            .await
            .unwrap()
            .unwrap();
            let listing = serde_json::to_value(listing).unwrap();
            let file_id = Uuid::parse_str(listing["files"][0]["fileId"].as_str().unwrap()).unwrap();
            let listing_generation =
                Uuid::parse_str(listing["generation"].as_str().unwrap()).unwrap();
            let scope_id = Uuid::parse_str(&scope).unwrap();
            let (label, sources) = device
                .scoped_selection(scope_id, listing_generation, &[file_id])
                .unwrap();
            let source = sources[0].clone();
            let inference = State::default();
            inference.page_ready();
            let binding = Binding {
                scope_id,
                listing_generation,
                session_id: inference.page_session().unwrap(),
                run_id: Uuid::new_v4(),
            };
            let registry = Registry::default();
            let (active, _) = registry.register(binding, 1, [0; 32]).unwrap();
            let semantic = json!({
                "presentation": "document", "semanticType": "fixture", "summary": "Synthetic reply",
                "observations": [], "topic": null, "likelyPurpose": null, "tags": [], "entities": [],
                "suggestedStem": null, "sensitivity": [], "uncertainty": []
            });
            let sent = Arc::new(AtomicBool::new(false));
            let context = Context {
                device,
                inference,
                provider: Arc::new(Fake {
                    sent: sent.clone(),
                    semantic: semantic.clone(),
                }),
                resolve_key: || Ok("fixture".into()),
            };
            let task = tauri::async_runtime::spawn(run(
                context,
                active.clone(),
                store.clone(),
                label,
                sources,
                ImageMode::Prepared,
                10_000_000,
                None,
                Default::default(),
            ));
            tokio::time::timeout(Duration::from_secs(5), async {
                while active.updates(0).phase != "awaitingConsent" {
                    tokio::task::yield_now().await;
                }
                assert!(!sent.load(Ordering::Acquire));
                active.begin_review().unwrap();
                assert!(active.approve(true));
                let receipt = loop {
                    if let Some(candidate) = active.updates(0).candidates.first() {
                        assert_eq!(candidate.value, semantic);
                        break candidate.receipt;
                    }
                    tokio::task::yield_now().await;
                };
                assert!(sent.load(Ordering::Acquire));
                assert!(active.verdict(receipt, true));
                assert!(!active.verdict(receipt, false));
                task.await.unwrap();
                assert_eq!(active.updates(0).phase, "terminal");
                assert_eq!(active.updates(0).counts.get("succeeded"), Some(&1));
                let result = store
                    .lookup(Lookup {
                        workspace: source.workspace.clone(),
                        object: source.object,
                        stamp: source.stamp,
                        image_representation: "standard",
                        provider: file::PROVIDER,
                        model: &file::CONFIG.model,
                        schema: &file::CONFIG.name,
                        pipeline: file::CONFIG.pipeline_revision,
                        receipt: Some(receipt),
                    })
                    .await
                    .unwrap()
                    .unwrap();
                assert!(result.published);
                assert_eq!(result.result, semantic);
                let history = serde_json::to_value(
                    store
                        .history(
                            HistoryQuery::Runs {
                                workspace_id: Uuid::parse_str(&source.workspace).unwrap(),
                            },
                            None,
                        )
                        .await
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(history["rows"][0]["cost"], 40_000);
                assert_eq!(history["rows"][0]["analyzed"], 1);
            })
            .await
            .expect("offline run drains");
            drop(store);
            let _ = std::fs::remove_dir_all(base);
        });
    }

    #[test]
    fn scheduler_backfills_on_completion_and_bounds_ten_thousand_jobs() {
        tauri::async_runtime::block_on(async {
            for limit in [1, WORK_SLOTS] {
                let (tx, mut rx) = tokio::sync::mpsc::channel(1);
                let gates = Arc::new(Semaphore::new(0));
                let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let worker_gates = gates.clone();
                let worker_completed = completed.clone();
                let run = tokio::spawn(async move {
                    schedule(
                        0..10_000,
                        limit,
                        || false,
                        |index| {
                            let tx = tx.clone();
                            let gates = worker_gates.clone();
                            let completed = worker_completed.clone();
                            async move {
                                if index <= limit {
                                    tx.send(index).await.unwrap();
                                    gates.acquire().await.unwrap().forget();
                                }
                                completed.fetch_add(1, Ordering::Relaxed);
                            }
                        },
                        || {},
                        || panic!("worker panic"),
                    )
                    .await
                });
                let mut initially_started = Vec::new();
                for _ in 0..limit {
                    initially_started.push(rx.recv().await.unwrap());
                }
                initially_started.sort_unstable();
                assert_eq!(initially_started, (0..limit).collect::<Vec<_>>());
                assert!(rx.try_recv().is_err());
                gates.add_permits(1);
                assert_eq!(rx.recv().await, Some(limit));
                gates.add_permits(limit);
                assert_eq!(run.await.unwrap(), (10_000, false));
                assert_eq!(completed.load(Ordering::Relaxed), 10_000);
            }
        });
    }

    #[test]
    fn approval_and_delivered_verdict_each_have_one_winner() {
        let binding = Binding {
            session_id: Uuid::new_v4(),
            scope_id: Uuid::new_v4(),
            listing_generation: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
        };
        let registry = Registry::default();
        let (run, fresh) = registry.register(binding, 1, [0; 32]).unwrap();
        assert!(fresh);
        assert!(!registry.register(binding, 1, [0; 32]).unwrap().1);
        assert!(registry.register(binding, 1, [1; 32]).is_err());
        let (send, mut received) = oneshot::channel();
        let (verdict, mut verdict_reply) = oneshot::channel();
        let receipt = Uuid::new_v4();
        {
            let mut data = run.data.lock().unwrap();
            data.phase = "awaitingConsent";
            data.approval = Some(send);
            data.candidates.insert(
                receipt,
                Pending {
                    value: json!({}),
                    verdict: Some(verdict),
                    delivered: false,
                    staged_at: Instant::now(),
                },
            );
        }
        assert!(run.begin_review().is_ok());
        assert!(run.begin_review().is_err());
        assert!(run.approve(true));
        assert!(!run.approve(true));
        assert_eq!(received.try_recv().unwrap(), true);
        assert!(!run.verdict(receipt, true));
        assert_eq!(run.updates(0).candidates[0].receipt, receipt);
        assert!(run.verdict(receipt, true));
        assert!(!run.verdict(receipt, false));
        assert_eq!(verdict_reply.try_recv().unwrap(), true);
    }
}
