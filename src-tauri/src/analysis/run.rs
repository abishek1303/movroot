use super::policy::{PREPARE_SLOTS, WORK_SLOTS};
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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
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
pub(crate) struct Registry(
    Mutex<(Option<Arc<Active>>, Option<(Uuid, u32, [u8; 32])>)>,
    Mutex<VecDeque<StartCancellation>>,
);

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StartCancellation {
    pub session_id: Uuid,
    pub scope_id: Uuid,
    pub listing_generation: Uuid,
    pub start_request_id: u32,
}

impl StartCancellation {
    fn matches(self, binding: Binding, request: u32) -> bool {
        self.session_id == binding.session_id
            && self.scope_id == binding.scope_id
            && self.listing_generation == binding.listing_generation
            && self.start_request_id == request
    }
}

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
        if self
            .1
            .lock()
            .unwrap()
            .iter()
            .any(|cancelled| cancelled.matches(binding, request))
        {
            return Err(DeviceError::Cancelled);
        }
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

    pub fn start_cancelled(&self, request: StartCancellation) -> bool {
        self.1.lock().unwrap().contains(&request)
    }

    pub fn cancel_start(&self, request: StartCancellation) {
        let registry = self.0.lock().unwrap();
        if let Some(run) = registry.0.as_ref()
            && registry
                .1
                .is_some_and(|(_, id, _)| request.matches(run.binding, id))
        {
            run.stop("cancelled");
        }
        let mut cancelled = self.1.lock().unwrap();
        if !cancelled.contains(&request) {
            if cancelled.len() == 16 {
                cancelled.pop_front();
            }
            cancelled.push_back(request);
        }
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

    pub fn is_live_for_scope(&self, scope: Uuid) -> bool {
        self.0.lock().unwrap().0.as_ref().is_some_and(|run| {
            run.binding.scope_id == scope
                && !run.cancelled.load(Ordering::Acquire)
                && run.data.lock().unwrap().finished_at.is_none()
        })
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

    pub(crate) fn finish(&self, reason: Option<&'static str>) {
        let mut data = self.data.lock().unwrap();
        data.phase = "terminal";
        data.reason = data.reason.or(reason);
        data.finished_at = Some(Instant::now());
        self.changed.notify_waiters();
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
            if candidates.len() == 8 {
                break;
            }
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
    fresh_scan: bool,
    summarize_metadata: bool,
    sample_video: bool,
}

pub(crate) async fn coordinate(
    window: WebviewWindow,
    device: DeviceState,
    _background_read: Option<crate::device::mutation::ReadLease>,
    active: Arc<Active>,
    store: Store,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
    fresh_scan: bool,
) {
    let context = Context {
        device,
        inference: window.state::<State>().inner().clone(),
        provider: Arc::new(Meta(window.state::<reqwest::Client>().inner().clone())),
        resolve_key: super::resolve_file_key,
        fresh_scan,
        summarize_metadata: _background_read.is_none(),
        sample_video: cfg!(target_os = "macos"),
    };
    run(
        context, active, store, sources, mode, budget, parent, retry_ids,
    )
    .await;
}

async fn run(
    context: Context,
    active: Arc<Active>,
    store: Store,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
) {
    let watchdog = tauri::async_runtime::spawn({
        let active = active.clone();
        let inference = context.inference.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let provider_waiting = inference.file_send_delay() >= Duration::from_secs(1);
                let idle = {
                    let mut data = active.data.lock().unwrap();
                    if data.finished_at.is_some() {
                        return;
                    }
                    if provider_waiting {
                        data.last_change = Instant::now();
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
        &context, &active, &store, sources, mode, budget, parent, retry_ids,
    )
    .await;
    watchdog.abort();
    active.finish(result.err());
}

async fn coordinate_inner(
    context: &Context,
    active: &Arc<Active>,
    store: &Store,
    sources: Vec<CatalogResource>,
    mode: ImageMode,
    budget: i64,
    parent: Option<Uuid>,
    retry_ids: std::collections::HashSet<Uuid>,
) -> Result<(), &'static str> {
    if sources.is_empty() {
        return Ok(());
    }
    let workspace = sources[0].workspace.clone();
    let members = if let Some(parent) = parent {
        store
            .continuation(parent, workspace.clone())
            .await
            .map_err(|_| "persistenceUnavailable")?
            .into_iter()
            .map(|member| (member.object.clone(), member))
            .collect()
    } else {
        std::collections::HashMap::new()
    };
    let mut versions = Vec::with_capacity(sources.len());
    for group in sources.chunks(256) {
        active.admit(context, || ()).map_err(|_| "revoked")?;
        versions.extend(
            store
                .versions_for_analysis(
                    workspace.clone(),
                    group
                        .iter()
                        .map(|source| (source.object.clone(), source.stamp.clone()))
                        .collect(),
                )
                .await
                .map_err(|_| "persistenceUnavailable")?,
        );
    }
    let pending = versions
        .iter()
        .enumerate()
        .filter_map(|(ordinal, version)| {
            Some(RunFile {
                version: version.clone()?,
                representation: "standard",
                digest: [0; 32],
                reused: None,
                ordinal: Some(ordinal),
                excluded: Some("notPrepared"),
            })
        })
        .collect();
    let _lease = context
        .inference
        .begin_file_run(active.binding.session_id)
        .map_err(|failure| failure.code)?;
    active.admit(context, || ()).map_err(|_| "revoked")?;
    store
        .begin_run_bound(run_record(
            active,
            store,
            workspace,
            mode,
            budget,
            parent,
            pending,
            context.fresh_scan,
        ))
        .await
        .map_err(|_| "persistenceUnavailable")?;
    active.data.lock().unwrap().phase = "running";

    let workers = Arc::new(Workers {
        context: context.clone(),
        active: active.clone(),
        store: store.clone(),
        mode,
        key: Default::default(),
        preparation: Semaphore::new(PREPARE_SLOTS),
        images: Semaphore::new(1),
        database: Semaphore::new(1),
    });
    let ids: Vec<_> = sources.iter().map(CatalogResource::file_id).collect();
    let (started, _) = schedule(
        sources.into_iter().zip(versions).enumerate(),
        WORK_SLOTS,
        || active.admissions_closed.load(Ordering::Acquire),
        |(ordinal, (source, version))| {
            let worker = workers.clone();
            let id = source.file_id();
            let retry = retry_ids.contains(&id);
            let member = members.get(&source.object).map(|member| {
                (
                    member.stamp.clone(),
                    member.digest.clone(),
                    member.representation.clone(),
                    member.not_prepared,
                )
            });
            async move {
                let mut row = Change::new(id, "failed");
                let outcome = worker
                    .process(
                        source,
                        ordinal,
                        version,
                        parent.is_some(),
                        member,
                        retry,
                        &mut row,
                    )
                    .await;
                if let Err(reason) = outcome {
                    match reason {
                        "persistenceUnavailable" => worker.active.stop(reason),
                        "validationTimeout"
                        | "authentication"
                        | "accessDenied"
                        | "credentialMissing"
                        | "credentialStore"
                        | "credentialConfiguration" => worker.active.stop_admissions(reason),
                        _ => {}
                    }
                    if reason == "cancelled" {
                        row.state = "cancelled";
                    } else {
                        row.error = Some(reason);
                    }
                }
                worker.active.record(row);
            }
        },
        || active.data.lock().unwrap().phase = "draining",
        || active.stop("persistenceUnavailable"),
    )
    .await;
    let reason = active.data.lock().unwrap().reason;
    for &id in &ids[started..] {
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

struct Workers {
    context: Context,
    active: Arc<Active>,
    store: Store,
    mode: ImageMode,
    key: tokio::sync::OnceCell<Result<String, &'static str>>,
    preparation: Semaphore,
    images: Semaphore,
    database: Semaphore,
}

impl Workers {
    async fn process(
        &self,
        source: CatalogResource,
        ordinal: usize,
        version: Option<String>,
        continuing: bool,
        member: Option<(Vec<u8>, Option<Vec<u8>>, String, bool)>,
        authorized_retry: bool,
        row: &mut Change,
    ) -> Result<(), &'static str> {
        let id = source.file_id();
        let exclude = |row: &mut Change, error| {
            row.state = "excluded";
            row.entry = Some(
                json!({"fileId":id,"name":source.name(),"extension":source.extension(),"status":"excluded","error":error}),
            );
        };
        let Some(version) = version else {
            exclude(row, DeviceError::ResourceChanged);
            return Ok(());
        };
        let mut ledger = RunFile {
            version,
            representation: "standard",
            digest: [0; 32],
            reused: None,
            ordinal: Some(ordinal),
            excluded: None,
        };
        // Queue likely images outside the general preparation pool. Magic bytes
        // and the decoder still enforce the actual format and allocation limits.
        let extension = source.extension().to_ascii_lowercase();
        let summarize_metadata = self.context.summarize_metadata && !continuing;
        let sample_video = cfg!(target_os = "macos")
            && self.context.sample_video
            && summarize_metadata
            && matches!(extension.as_str(), "mov" | "mp4" | "m4v");
        let image = if sample_video || matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
            Some(tokio::select! {
                _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
                slot = self.images.acquire() => slot.map_err(|_| "unavailable")?,
            })
        } else {
            None
        };
        let permit = tokio::select! {
            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
            slot = self.preparation.acquire() => slot.map_err(|_| "unavailable")?,
        };
        let memory = tokio::select! {
            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
            slot = crate::device::resources::PREPARATION_MEMORY.acquire_many(source.preparation_weight()) => slot.map_err(|_| "unavailable")?,
        };
        let read = background_read().await.map_err(|_| "unavailable")?;
        let worker = source.clone();
        let cancelled = self.active.cancelled.clone();
        let mode = self.mode;
        let prepared = tauri::async_runtime::spawn_blocking(move || {
            let _admission = (read, memory);
            #[cfg(target_os = "macos")]
            if sample_video {
                return worker.prepare_video_frame(&extension, &cancelled);
            }
            let mut input = worker.prepare_for_run(mode, &cancelled)?;
            if summarize_metadata
                && let crate::device::analysis::AnalysisInput::Metadata(metadata) = &input
                && matches!(
                    metadata.kind,
                    "archive" | "audio" | "video" | "pdf" | "image" | "data" | "text"
                )
                && !cancelled.load(Ordering::Acquire)
                && let Ok(digest) = worker.digest()
            {
                let mut facts =
                    serde_json::to_value(metadata).map_err(|_| DeviceError::Unavailable)?;
                let name = worker.name();
                if name.len() <= 160 && !crate::organization::run::private(&name) {
                    facts["filename"] = json!(name);
                }
                input = crate::device::analysis::AnalysisInput::Prepared(
                    crate::device::analysis::PreparedFile {
                        format: "text",
                        content: crate::device::analysis::Content::Text(facts.to_string()),
                        coverage: crate::device::analysis::AnalysisCoverage::Metadata {
                            source_bytes: metadata.source_bytes as usize,
                        },
                    },
                    digest,
                );
            }
            Ok(input)
        })
        .await
        .map_err(|_| "unavailable")?;
        drop(image);
        let (prepared, digest) = match prepared {
            Ok(crate::device::analysis::AnalysisInput::Prepared(prepared, digest)) => {
                (prepared, digest)
            }
            Ok(crate::device::analysis::AnalysisInput::Metadata(metadata)) => {
                exclude(row, DeviceError::UnsupportedResource);
                row.entry.as_mut().unwrap()["metadata"] = json!(metadata);
                ledger.excluded = Some("metadataOnly");
                self.save_file(&source, ledger).await?;
                return Ok(());
            }
            Err(DeviceError::Cancelled) => return Err("cancelled"),
            Err(error) => {
                exclude(row, error);
                ledger.excluded = Some(error.code());
                self.save_file(&source, ledger).await?;
                return Ok(());
            }
        };
        let bytes = match &prepared.content {
            crate::device::analysis::Content::Text(text) => text.len(),
            crate::device::analysis::Content::Image { bytes, .. }
            | crate::device::analysis::Content::Original(bytes) => bytes.len(),
        };
        let weight = (bytes * 4).div_ceil(1024 * 1024) as u32 + 1;
        let payload = tokio::select! {
            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
            slot = crate::device::resources::PAYLOAD.acquire_many(weight) => slot.map_err(|_| "unavailable")?,
        };
        ledger.representation = match prepared.coverage {
            crate::device::analysis::AnalysisCoverage::Metadata { .. } => "metadata",
            crate::device::analysis::AnalysisCoverage::Image { .. }
            | crate::device::analysis::AnalysisCoverage::VideoFrame { .. } => "preparedImage",
            crate::device::analysis::AnalysisCoverage::Original {
                dimensions: Some(_),
                ..
            } => "originalImage",
            _ => "standard",
        };
        ledger.digest = digest;
        if continuing
            && member
                .as_ref()
                .is_none_or(|(stamp, previous, representation, pending)| {
                    stamp != &source.stamp
                        || previous.as_deref().is_some_and(|value| value != digest)
                        || (!pending
                            && (previous.is_none() || representation != ledger.representation))
                })
        {
            exclude(row, DeviceError::ResourceChanged);
            ledger.excluded = Some("resourceChanged");
            self.save_file(&source, ledger).await?;
            return Ok(());
        }
        row.entry = Some(
            json!({"fileId":id,"name":source.name(),"extension":source.extension(),"status":"ready","format":prepared.format,"coverage":prepared.coverage}),
        );
        let cached = if self.context.fresh_scan {
            None
        } else {
            let _database = self
                .database
                .acquire()
                .await
                .map_err(|_| "persistenceUnavailable")?;
            let cached = self
                .store
                .lookup(crate::persistence::results::Lookup {
                    workspace: source.workspace.clone(),
                    object: source.object.clone(),
                    stamp: source.stamp.clone(),
                    image_representation: ledger.representation,
                    provider: file::PROVIDER,
                    model: &file::CONFIG.model,
                    schema: &file::CONFIG.name,
                    pipeline: file::CONFIG.pipeline_revision,
                    receipt: None,
                })
                .await
                .map_err(|_| "persistenceUnavailable")?;
            match cached {
                Some(cached) => Some(cached),
                None if ledger.representation == "metadata" => None,
                None => self
                    .store
                    .compatible_prior_result(
                        ledger.version.clone(),
                        digest,
                        ledger.representation,
                        prepared.format,
                    )
                    .await
                    .map_err(|_| "persistenceUnavailable")?,
            }
        };
        if let Some(cached) = cached.filter(|cached| {
            cached.digest == digest
                && cached.format == prepared.format
                && file::validate_semantic(&cached.result).is_some()
        }) {
            drop(permit);
            drop(payload);
            drop(prepared);
            if !cached.published {
                let accepted = self
                    .active
                    .await_verdict(id, cached.receipt, cached.result.clone())
                    .await?;
                if !same_digest(&source, digest).await? {
                    return Err("resourceChanged");
                }
                let validator = self.active.clone();
                let context = self.context.clone();
                let saved = self
                    .store
                    .publish_checked(cached.receipt, cached.version, accepted, None, move || {
                        validator.admit(&context, || ()).is_ok()
                    })
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                if !saved || !accepted {
                    return Err(if saved {
                        "schemaMismatch"
                    } else {
                        "resourceChanged"
                    });
                }
            }
            ledger.reused = Some(cached.receipt);
            row.state = if ledger.representation == "metadata" {
                "summarized"
            } else {
                "reused"
            };
            self.save_file(&source, ledger).await?;
            row.receipt = Some(cached.receipt);
            row.result = Some(super::progress::project(cached.result));
            return Ok(());
        }
        let database = self
            .database
            .acquire()
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let retry = self
            .store
            .requires_retry(
                ledger.version.clone(),
                digest,
                ledger.representation,
                self.context.fresh_scan,
            )
            .await
            .map_err(|_| "persistenceUnavailable")?;
        drop(database);
        if retry && !authorized_retry {
            ledger.excluded = Some("retryRequired");
            self.save_file(&source, ledger).await?;
            return Err("retryRequired");
        }
        let (id, version) = self.save_file(&source, ledger.clone()).await?;
        ledger.version = version;
        drop(permit);
        self.active
            .admit(&self.context, || ())
            .map_err(|_| "cancelled")?;
        let key = self
            .key
            .get_or_init(|| async {
                tauri::async_runtime::spawn_blocking(self.context.resolve_key)
                    .await
                    .map_err(|_| "credentialStore")?
                    .map_err(|error| error.code)
            })
            .await
            .as_ref()
            .map_err(|error| *error)?;
        let outcome = self
            .dispatch(
                &source,
                id,
                &ledger,
                retry,
                key,
                prepared,
                payload,
                &mut row.metrics,
            )
            .await;
        match outcome {
            Ok((receipt, semantic)) => {
                row.state = if ledger.representation == "metadata" {
                    "summarized"
                } else {
                    "succeeded"
                };
                row.receipt = Some(receipt);
                row.result = Some(super::progress::project(semantic));
                Ok(())
            }
            Err(reason) => {
                if !matches!(reason, "cancelled" | "persistenceUnavailable") {
                    self.store
                        .fail_queued(id, reason)
                        .await
                        .map_err(|_| "persistenceUnavailable")?;
                }
                Err(reason)
            }
        }
    }

    async fn save_file(
        &self,
        source: &CatalogResource,
        ledger: RunFile,
    ) -> Result<(Uuid, String), &'static str> {
        let _database = self
            .database
            .acquire()
            .await
            .map_err(|_| "persistenceUnavailable")?;
        self.store
            .append_run_file(self.active.binding.run_id, source.workspace.clone(), ledger)
            .await
            .map_err(|_| "persistenceUnavailable")?
            .ok_or("resourceChanged")
    }
}

async fn same_digest(source: &CatalogResource, digest: [u8; 32]) -> Result<bool, &'static str> {
    let read = background_read().await.map_err(|_| "unavailable")?;
    let source = source.clone();
    let fresh = tauri::async_runtime::spawn_blocking(move || {
        let _read = read;
        source.digest().ok()
    })
    .await
    .map_err(|_| "unavailable")?;
    Ok(fresh == Some(digest))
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
    fresh_scan: bool,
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
        fresh_scan,
    }
}

impl Workers {
    async fn dispatch(
        &self,
        source: &CatalogResource,
        ledger_id: Uuid,
        ledger: &RunFile,
        retry: bool,
        key: &str,
        prepared: crate::device::analysis::PreparedFile,
        payload: tokio::sync::SemaphorePermit<'_>,
        metrics: &mut Option<Value>,
    ) -> Result<(Uuid, Value), &'static str> {
        let id = source.file_id();
        let digest = ledger.digest;
        let reserve = if prepared.format == "pdf" {
            super::POLICY.pdf_reserve
        } else {
            super::POLICY.reserve
        };
        let tokens = match &prepared.content {
            crate::device::analysis::Content::Text(text) => text.len() + 3_072,
            _ => 16_384,
        };
        let format = prepared.format;
        let coverage =
            serde_json::to_string(&prepared.coverage).map_err(|_| "persistenceUnavailable")?;
        const MAX_RATE_LIMIT_RETRIES: u8 = 3;
        let provider = self.context.provider.clone();
        let body = tauri::async_runtime::spawn_blocking(move || provider.encode(&prepared))
            .await
            .map_err(|_| "unavailable")?
            .map_err(|failure| failure.code)?;
        let mut rate_limit_retries = 0;
        let (attempt, failure, usage, result, status, transport_started) = loop {
            self.active
                .admit(&self.context, || ())
                .map_err(|_| "cancelled")?;
            if self.active.admissions_closed.load(Ordering::Acquire) {
                return Err("cancelled");
            }
            let attempt = loop {
                let settled = self.active.settled.notified();
                tokio::pin!(settled);
                settled.as_mut().enable();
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
                    .reserve_scheduled(ledger_id, reserve, &file::PRICING.checked_on, retry)
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                drop(database);
                match reservation {
                    Reservation::Reserved(id) => break id,
                    Reservation::BudgetExceeded => return Err("budgetExceeded"),
                    Reservation::Unavailable => return Err("unavailable"),
                    Reservation::WaitForSettlement => {
                        tokio::select! {
                            _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
                            _ = settled => {},
                        }
                    }
                }
            };
            // Reservation can wait for earlier replies. Recheck the exact source afterward.
            let admitted = async {
                if !same_digest(source, digest).await? { return Err("resourceChanged"); }
                let mut recheck = false;
                loop {
                    let wait = self.active.settled.notified();
                    tokio::pin!(wait);
                    wait.as_mut().enable();
                    let decision = self.active.admit(&self.context, || {
                        if self.active.admissions_closed.load(Ordering::Acquire) {
                            return Err(crate::inference::Failure::new("cancelled"));
                        }
                        self.context.inference.claim_file_send(self.active.binding.session_id, tokens)
                    }).map_err(|_| "cancelled")?;
                    match decision {
                        Ok(()) => {
                            let marked = async {
                                if recheck && !same_digest(source, digest).await? {
                                    return Err("resourceChanged");
                                }
                                let _db = self.database.acquire().await.map_err(|_| "persistenceUnavailable")?;
                                self.active.admit(&self.context, || ()).map_err(|_| "cancelled")?;
                                if !self.store.mark_possible_send(attempt).await.map_err(|_| "persistenceUnavailable")? {
                                    return Err("persistenceUnavailable");
                                }
                                self.active.admit(&self.context, || ()).map_err(|_| "cancelled")?;
                                if self.active.admissions_closed.load(Ordering::Acquire) {
                                    return Err("cancelled");
                                }
                                Ok(())
                            }.await;
                            if let Err(error) = marked {
                                self.context.inference.finish_file_send(None, None, None, Default::default(), Duration::ZERO);
                                return Err(error);
                            }
                            return Ok(());
                        },
                        Err(error) if matches!(error.code, "busy" | "rateLimited") => {
                            let delay = self.context.inference.file_send_delay_for(tokens);
                            recheck |= delay >= Duration::from_secs(1);
                            let timer = async {
                                if delay.is_zero() { tokio::time::sleep(Duration::from_millis(20)).await; }
                                else { tokio::time::sleep(delay).await; }
                            };
                            tokio::select! {
                                _ = self.active.wait_stop(&self.active.admissions_closed) => return Err("cancelled"),
                                _ = wait => {},
                                _ = timer => {},
                            }

                        }
                        Err(error) => return Err(error.code),
                    }
                }
            }
            .await;
            if let Err(code) = admitted {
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
            self.active.record(Change::new(id, "dispatching"));
            let transport_started = Instant::now();
            crate::inference::benchmark_event(
                "analysis",
                attempt,
                "start",
                json!({ "run": self.active.binding.run_id, "retry": retry || rate_limit_retries != 0 }),
            );
            let outcome = tokio::select! {
                biased;
                reply = super::provider::send_bounded(self.context.provider.as_ref(), key, body.clone(), crate::inference::transport::REQUEST_TIMEOUT) => Some(reply),
                _ = self.active.stopped() => None,
            };
            let rate_limit_rejected = outcome
                .as_ref()
                .is_some_and(|reply| reply.rate_limit_rejected);
            let (failure, usage, result, status, hint, quota) = match outcome {
                Some(outcome) => (
                    outcome.failure.map(|failure| failure.code),
                    outcome.usage,
                    outcome.semantic,
                    outcome.status,
                    outcome.cooldown,
                    outcome.quota,
                ),
                None => (
                    Some("cancelled"),
                    None,
                    None,
                    None,
                    None,
                    Default::default(),
                ),
            };
            crate::inference::benchmark_event(
                "analysis",
                attempt,
                "end",
                json!({
                    "elapsedMs": transport_started.elapsed().as_millis(), "status": status, "retryAfterSeconds": hint
                }),
            );
            if crate::inference::benchmark_enabled()
                && usage.as_ref().is_some_and(|usage| {
                    file::benchmark_reserve().is_none_or(|reserve| usage.cost > reserve)
                })
            {
                self.active.stop_admissions("budgetExceeded");
            }
            self.context.inference.finish_file_send(
                status,
                failure,
                hint,
                quota,
                transport_started.elapsed(),
            );
            if rate_limit_rejected {
                let database = self
                    .database
                    .acquire()
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                let released = self.store.release_rate_limit(attempt).await;
                drop(database);
                self.active.settled.notify_waiters();
                released.map_err(|_| "persistenceUnavailable")?;
                if rate_limit_retries == MAX_RATE_LIMIT_RETRIES {
                    return Err("rateLimited");
                }
                rate_limit_retries += 1;
                continue;
            }
            break (attempt, failure, usage, result, status, transport_started);
        };
        drop(body);
        drop(payload);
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
        let result = result.ok_or("schemaMismatch")?;
        let accepted = self
            .active
            .await_verdict(id, receipt, result.clone())
            .await?;
        let read = background_read().await.map_err(|_| "unavailable")?;
        let source = source.clone();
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
                ledger.version.clone(),
                accepted,
                Some(ledger_id),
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
    fn scoped_run_retries_a_rejection_and_publishes_only_after_validation() {
        use crate::{
            device::analysis::PreparedFile,
            inference::Failure,
            persistence::{history::HistoryQuery, results::Lookup},
        };
        use std::{pin::Pin, sync::atomic::AtomicUsize};

        struct Fake {
            sent: Arc<AtomicUsize>,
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
                    let previous = self.sent.fetch_add(1, Ordering::AcqRel);
                    if previous == 0 {
                        return super::super::provider::Outcome {
                            failure: Some(Failure::new("rateLimited")),
                            usage: None,
                            semantic: None,
                            status: Some(429),
                            rate_limit_rejected: true,
                            cooldown: Some(1),
                            quota: Default::default(),
                        };
                    }
                    assert_eq!(previous, 1);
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
                        rate_limit_rejected: false,
                        cooldown: None,
                        quota: Default::default(),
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
            let (_, sources) = device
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
            let sent = Arc::new(AtomicUsize::new(0));
            let context = Context {
                device,
                inference,
                provider: Arc::new(Fake {
                    sent: sent.clone(),
                    semantic: semantic.clone(),
                }),
                resolve_key: || Ok("fixture".into()),
                fresh_scan: false,
                summarize_metadata: false,
                sample_video: false,
            };
            let task = tauri::async_runtime::spawn(run(
                context,
                active.clone(),
                store.clone(),
                sources,
                ImageMode::Prepared,
                10_000_000,
                None,
                Default::default(),
            ));
            tokio::time::timeout(Duration::from_secs(5), async {
                let receipt = loop {
                    if let Some(candidate) = active.updates(0).candidates.first() {
                        assert_eq!(candidate.value, semantic);
                        break candidate.receipt;
                    }
                    tokio::task::yield_now().await;
                };
                assert_eq!(sent.load(Ordering::Acquire), 2);
                let released = store
                    .read(|db| {
                        Ok(db.query_row(
                            "SELECT count(*) FROM inference_attempts
                         WHERE attempt_no=1 AND accounting_state='released'
                         AND failure_code='rateLimited' AND dispatched_at IS NOT NULL",
                            [],
                            |row| row.get::<_, i64>(0),
                        )?)
                    })
                    .await
                    .unwrap();
                assert_eq!(released, 1);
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

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn mixed_run_dispatches_concurrently_publishes_independently_and_reuses_cache() {
        use crate::{device::analysis::PreparedFile, inference::Failure};
        use std::{pin::Pin, sync::atomic::AtomicUsize};

        struct Fake {
            live: AtomicUsize,
            peak: AtomicUsize,
            calls: AtomicUsize,
            slow: AtomicBool,
            release_slow: Notify,
            overlap: Notify,
            payload_peak: AtomicUsize,
        }
        impl Provider for Fake {
            fn encode(&self, prepared: &PreparedFile) -> Result<String, Failure> {
                file::request(prepared)
            }
            fn send<'a>(
                &'a self,
                _: &'a str,
                body: String,
            ) -> Pin<Box<dyn Future<Output = super::super::provider::Outcome> + Send + 'a>>
            {
                Box::pin(async move {
                    self.calls.fetch_add(1, Ordering::Relaxed);
                    let live = self.live.fetch_add(1, Ordering::Relaxed) + 1;
                    self.peak.fetch_max(live, Ordering::Relaxed);
                    if live == 8 {
                        self.overlap.notify_waiters();
                    }
                    self.payload_peak.fetch_max(
                        128 - crate::device::resources::PAYLOAD.available_permits(),
                        Ordering::Relaxed,
                    );
                    assert!(
                        !body.contains("private-fixture") && !body.contains("archived members")
                    );
                    if body.contains("file metadata only") {
                        assert!(
                            (body.contains("f-archive.zip") && body.contains("archiveTypes"))
                                || body.contains("video-midpoint.mov")
                        );
                        assert!(!body.contains("input_file") && !body.contains("input_image"));
                    }
                    if body.contains("one frame sampled") {
                        assert!(body.contains("data:image/jpeg;base64,"));
                        assert!(!body.contains("video-midpoint.mov"));
                    }
                    let slow = body.contains("Slow test marker");
                    let timeout = body.contains("Timeout test marker");
                    if slow {
                        self.slow.store(true, Ordering::Release);
                    }
                    if slow {
                        self.release_slow.notified().await;
                    } else {
                        loop {
                            let overlap = self.overlap.notified();
                            tokio::pin!(overlap);
                            overlap.as_mut().enable();
                            if self.peak.load(Ordering::Relaxed) >= 8 {
                                break;
                            }
                            overlap.await;
                        }
                    }
                    if slow {
                        self.slow.store(false, Ordering::Release);
                    }
                    self.live.fetch_sub(1, Ordering::Relaxed);
                    super::super::provider::Outcome {
                        failure: timeout.then(|| Failure::new("timeout")),
                        usage: (!timeout).then_some(crate::persistence::runs::Usage {input: 200, output: 40, cached: None, reasoning: None, cost: 40_000, upper_estimate: true}),
                        semantic: (!timeout).then(|| json!({
                            "presentation": "document", "semanticType": "fixture", "summary": "Synthetic reply",
                            "observations": [], "topic": null, "likelyPurpose": null, "tags": [], "entities": [],
                            "suggestedStem": null, "sensitivity": [], "uncertainty": []
                        })),
                        status: (!timeout).then_some(200), rate_limit_rejected: false,
                        cooldown: None, quota: Default::default(),
                    }
                })
            }
        }
        tauri::async_runtime::block_on(async {
            let root = std::fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!("movroot-mixed-{}", Uuid::new_v4()));
            let folder = root.join("scope");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("a-slow.txt"), "Slow test marker").unwrap();
            std::fs::write(folder.join("b-timeout.txt"), "Timeout test marker").unwrap();
            for i in 0..24 {
                std::fs::write(
                    folder.join(format!("c-{i:02}.txt")),
                    "Fast synthetic content",
                )
                .unwrap();
            }
            std::fs::write(
                folder.join("d-large.csv"),
                b"label,value\nfixture,42\n".repeat(400_000),
            )
            .unwrap();
            std::fs::write(
                folder.join("e-office.docx"),
                crate::device::archive_fixture(
                    "word/document.xml",
                    b"<w:p><w:t>Office sample</w:t></w:p>",
                ),
            )
            .unwrap();
            std::fs::write(
                folder.join("f-archive.zip"),
                crate::device::archive_fixture(
                    "private-fixture.txt",
                    b"Do not transmit archived members",
                ),
            )
            .unwrap();
            std::fs::File::create(folder.join("g-large.mp4"))
                .unwrap()
                .set_len(128 * 1024 * 1024)
                .unwrap();
            std::fs::write(
                folder.join("video-midpoint.mov"),
                include_bytes!("../../../fixtures/test-media/video-midpoint.mov"),
            )
            .unwrap();
            #[cfg(target_os = "macos")]
            {
                use std::io::Write;
                let mut movie = std::fs::OpenOptions::new()
                    .append(true)
                    .open(folder.join("video-midpoint.mov"))
                    .unwrap();
                // A valid QuickTime padding atom makes the fixture exceed the
                // old limit without checking a large movie into the repo.
                let padding = 132u32 * 1024 * 1024;
                let length = movie.metadata().unwrap().len();
                movie.write_all(&padding.to_be_bytes()).unwrap();
                movie.write_all(b"free").unwrap();
                movie.set_len(length + u64::from(padding)).unwrap();
            }
            std::fs::write(folder.join("h-binary.bin"), [0, 128, 255]).unwrap();
            std::fs::write(folder.join("i-corrupt.csv"), [0, 128, 255]).unwrap();

            let store = Store::start(&root.join("store")).unwrap();
            let device = DeviceState::default();
            device.page_ready();
            let selected = device
                .finish_picker(device.begin_picker().unwrap(), Some(folder))
                .unwrap();
            let selection = serde_json::to_value(selected).unwrap();
            let scope = selection["scope"]["scopeId"].as_str().unwrap().to_owned();
            let scope_id = Uuid::parse_str(&scope).unwrap();
            let work = device.start(&scope, 1, None).unwrap().unwrap();
            let listing = tauri::async_runtime::spawn_blocking({
                let device = device.clone();
                let store = store.clone();
                move || device.discover_and_reconcile(work, Some(&Ok(store)))
            })
            .await
            .unwrap()
            .unwrap();
            let generation = listing.generation.unwrap();
            let ids = device.listing_files(scope_id, generation).unwrap();
            let (_, sources) = device.scoped_selection(scope_id, generation, &ids).unwrap();
            let inference = State::default();
            inference.page_ready();
            let registry = Registry::default();
            let binding = Binding {
                session_id: inference.page_session().unwrap(),
                scope_id,
                listing_generation: generation,
                run_id: Uuid::new_v4(),
            };
            let transport = Arc::new(Fake {
                live: 0.into(),
                peak: 0.into(),
                calls: 0.into(),
                slow: false.into(),
                release_slow: Notify::new(),
                overlap: Notify::new(),
                payload_peak: 0.into(),
            });
            let context = Context {
                device,
                inference,
                provider: transport.clone(),
                resolve_key: || Ok("synthetic".into()),
                fresh_scan: false,
                summarize_metadata: false,
                sample_video: false,
            };
            let mut published_while_slow = false;
            for attempt in 1..=3 {
                let binding = if attempt == 1 {
                    binding
                } else {
                    Binding {
                        run_id: Uuid::new_v4(),
                        ..binding
                    }
                };
                let active = registry
                    .register(binding, attempt, [attempt as u8; 32])
                    .unwrap()
                    .0;
                let scheduled = tauri::async_runtime::spawn(run(
                    Context {
                        fresh_scan: attempt == 3,
                        ..context.clone()
                    },
                    active.clone(),
                    store.clone(),
                    sources.clone(),
                    ImageMode::Prepared,
                    0,
                    None,
                    Default::default(),
                ));
                tokio::time::timeout(Duration::from_secs(12), async {
                    loop {
                        let packet = active.updates(0);
                        assert!(packet.candidates.len() <= 8);
                        for candidate in packet.candidates {
                            active.verdict(candidate.receipt, true);
                        }
                        if packet.counts.get("succeeded").copied().unwrap_or(0) > 0
                            && transport.slow.load(Ordering::Acquire)
                        {
                            published_while_slow = true;
                            transport.release_slow.notify_one();
                        }
                        if packet.phase == "terminal" {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap_or_else(|_| {
                    let packet = active.updates(0);
                    panic!(
                        "analysis attempt {attempt} stalled in {} with {:?}, {} sends and peak {}",
                        packet.phase,
                        packet.counts,
                        transport.calls.load(Ordering::Relaxed),
                        transport.peak.load(Ordering::Relaxed)
                    );
                });
                scheduled.await.unwrap();
                let packet = active.updates(0);
                assert_eq!(
                    packet
                        .counts
                        .get(if attempt == 2 { "reused" } else { "succeeded" }),
                    Some(&27)
                );
                assert_eq!(packet.counts.get("excluded"), Some(&5));
                assert_eq!(packet.counts.get("failed"), Some(&1));
                if attempt == 2 {
                    assert_eq!(transport.calls.load(Ordering::Relaxed), 28);
                }
                assert!(packet.rows.iter().any(|row| {
                    row.entry
                        .as_ref()
                        .is_some_and(|entry| entry["metadata"]["archiveTypes"]["txt"] == 1)
                }));
                assert!(packet.rows.iter().any(|row| {
                    row.entry
                        .as_ref()
                        .is_some_and(|entry| entry["coverage"]["strategy"] == "officeText")
                }));
                assert!(
                    packet
                        .rows
                        .iter()
                        .any(|row| row.entry.as_ref().is_some_and(|entry| {
                            entry["coverage"]["sourceBytes"].as_u64().unwrap_or(0) > 8 * 1024 * 1024
                                && entry["coverage"]["coveredBytes"].as_u64().unwrap_or(0)
                                    <= 32 * 1024
                        }))
                );
            }
            let reasons = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM analysis_run_items WHERE failure_code='decodeFailed'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(reasons, 3);
            assert!(published_while_slow);
            let peak = transport.peak.load(Ordering::Relaxed);
            eprintln!(
                "mixed scheduler peak in-flight requests: {peak}, peak reserved payload units: {}",
                transport.payload_peak.load(Ordering::Relaxed)
            );
            assert!(peak >= 8);
            assert_eq!(
                transport.calls.load(Ordering::Relaxed),
                55,
                "fresh scan reanalyzes cached content but skips the unresolved attempt"
            );
            let usage = serde_json::to_value(store.usage_summary().await.unwrap()).unwrap();
            assert_eq!(usage["estimated"], 54 * 40_000);
            assert_eq!(usage["reserved"], super::super::POLICY.reserve);
            let saved = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM analysis_results WHERE state='published'",
                        [],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(
                saved, 54,
                "both published rounds remain available to History"
            );
            let attempts = [
                ("f-archive.zip", false, "summarized", 56),
                ("f-archive.zip", false, "summarized", 56),
                ("video-midpoint.mov", false, "summarized", 57),
                ("video-midpoint.mov", true, "succeeded", 58),
                ("video-midpoint.mov", true, "reused", 58),
                ("g-large.mp4", true, "excluded", 58),
            ];
            for (index, (name, sample_video, state, sends)) in attempts.into_iter().enumerate() {
                if sample_video && !cfg!(target_os = "macos") {
                    break;
                }
                let attempt = 4 + index as u32;
                let source = sources.iter().find(|file| file.name() == name).unwrap();
                #[cfg(target_os = "macos")]
                if state == "succeeded" {
                    use crate::device::analysis::{AnalysisInput, Content};
                    let AnalysisInput::Prepared(frame, digest) = source
                        .prepare_video_frame("mov", &AtomicBool::new(false))
                        .unwrap()
                    else {
                        panic!("expected a prepared frame")
                    };
                    assert_eq!(source.digest().unwrap(), digest);
                    let Content::Image { bytes, .. } = frame.content else {
                        panic!("expected JPEG")
                    };
                    let frame = image::load_from_memory(&bytes).unwrap().to_rgb8();
                    let pixel = frame.get_pixel(32, 32).0;
                    assert!(
                        pixel[1] > 180 && pixel[0] < 70,
                        "expected a green midpoint frame"
                    );
                }
                let binding = Binding {
                    run_id: Uuid::new_v4(),
                    ..binding
                };
                let active = registry
                    .register(binding, attempt, [attempt as u8; 32])
                    .unwrap()
                    .0;
                let task = tauri::async_runtime::spawn(run(
                    Context {
                        summarize_metadata: true,
                        sample_video,
                        ..context.clone()
                    },
                    active.clone(),
                    store.clone(),
                    vec![source.clone()],
                    ImageMode::Prepared,
                    0,
                    None,
                    Default::default(),
                ));
                tokio::time::timeout(Duration::from_secs(35), async {
                    loop {
                        let packet = active.updates(0);
                        for candidate in packet.candidates {
                            active.verdict(candidate.receipt, true);
                        }
                        if packet.phase == "terminal" {
                            assert_eq!(
                                packet.counts.get(state),
                                Some(&1),
                                "{name}: {:?}",
                                packet
                                    .rows
                                    .iter()
                                    .map(|row| (
                                        row.state,
                                        row.error,
                                        row.entry
                                            .as_ref()
                                            .and_then(|entry| entry["error"].as_str())
                                    ))
                                    .collect::<Vec<_>>()
                            );
                            assert!(packet.rows.iter().any(|row| {
                                row.state == state
                                    && if state == "excluded" {
                                        row.entry.as_ref().is_some_and(|entry| {
                                            entry["error"] == "decodeFailed"
                                                && entry.get("metadata").is_none()
                                        })
                                    } else {
                                        row.result.as_ref().is_some_and(|result| {
                                            result["summary"] == "Synthetic reply"
                                        })
                                    }
                            }));
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("sampled video scenario {name} ({state}) timed out"));
                task.await.unwrap();
                assert_eq!(transport.calls.load(Ordering::Relaxed), sends);
            }
            let evidence = store
                .read(|db| {
                    Ok(db.query_row(
                "SELECT count(*) FROM published_file_result_refs WHERE representation='metadata'",
                [], |row| row.get::<_, i64>(0),
            )?)
                })
                .await
                .unwrap();
            assert_eq!(evidence, 0);
            drop(context);
            drop(store);
            let _ = std::fs::remove_dir_all(root);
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
    fn cancelled_start_cannot_admit_work_and_does_not_cancel_a_successor() {
        let registry = Registry::default();
        let binding = Binding {
            session_id: Uuid::new_v4(),
            scope_id: Uuid::new_v4(),
            listing_generation: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
        };
        let cancelled = StartCancellation {
            session_id: binding.session_id,
            scope_id: binding.scope_id,
            listing_generation: binding.listing_generation,
            start_request_id: 1,
        };
        registry.cancel_start(cancelled);
        assert!(matches!(
            registry.register(binding, 1, [0; 32]),
            Err(DeviceError::Cancelled)
        ));
        let (active, _) = registry.register(binding, 2, [0; 32]).unwrap();
        registry.cancel_start(cancelled);
        assert!(!active.cancelled.load(Ordering::Acquire));
        registry.cancel_start(StartCancellation {
            start_request_id: 2,
            ..cancelled
        });
        assert!(active.cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn registration_and_delivered_verdict_each_have_one_winner() {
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
        let (verdict, mut verdict_reply) = oneshot::channel();
        let receipt = Uuid::new_v4();
        {
            let mut data = run.data.lock().unwrap();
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
        assert!(!run.verdict(receipt, true));
        assert_eq!(run.updates(0).candidates[0].receipt, receipt);
        assert!(run.verdict(receipt, true));
        assert!(!run.verdict(receipt, false));
        assert_eq!(verdict_reply.try_recv().unwrap(), true);
    }
}
