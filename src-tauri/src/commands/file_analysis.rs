use crate::{
    device::{
        DeviceError, DeviceState,
        analysis::{self, ImageMode},
    },
    inference::file,
    persistence,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

static REVIEW_OPEN: AtomicBool = AtomicBool::new(false);

pub(crate) struct ReviewSlot;

impl ReviewSlot {
    pub(crate) fn acquire() -> Result<Self, DeviceError> {
        REVIEW_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| DeviceError::Busy)
    }
}

impl Drop for ReviewSlot {
    fn drop(&mut self) {
        REVIEW_OPEN.store(false, Ordering::Release);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CachedRequest {
    scope_id: String,
    file_ids: Vec<Uuid>,
    #[serde(default)]
    image_mode: ImageMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedFile {
    file_id: Uuid,
    #[serde(flatten)]
    stored: persistence::results::StoredResult,
}

pub(crate) struct CacheGate {
    pub concurrent: tokio::sync::Semaphore,
    staged: Mutex<HashMap<Uuid, Recovery>>,
}

struct Recovery {
    file: Uuid,
    mode: ImageMode,
    grant: Arc<AtomicBool>,
    until: Instant,
}

impl Default for CacheGate {
    fn default() -> Self {
        Self {
            concurrent: tokio::sync::Semaphore::new(2),
            staged: Mutex::new(HashMap::new()),
        }
    }
}

pub(crate) async fn verified_result(
    window: &WebviewWindow,
    scope: &str,
    file_id: Uuid,
    mode: ImageMode,
    receipt: Option<Uuid>,
) -> Result<Option<persistence::results::StoredResult>, DeviceError> {
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage.as_ref().map_err(|_| DeviceError::Unavailable)?;
    let device = window.state::<DeviceState>();
    let _workspace_read = device.mutation_read_lease()?;
    let resource = device.catalog_resource(scope, file_id)?;
    let candidate = store
        .lookup(persistence::results::Lookup {
            workspace: resource.workspace.clone(),
            object: resource.object.clone(),
            stamp: resource.stamp.clone(),
            image_representation: if mode == ImageMode::Original {
                "originalImage"
            } else {
                "preparedImage"
            },
            provider: file::PROVIDER,
            model: &file::CONFIG.model,
            schema: &file::CONFIG.name,
            pipeline: file::CONFIG.pipeline_revision,
            receipt,
        })
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let Some(candidate) = candidate else {
        return Ok(None);
    };
    if file::validate_semantic(&candidate.result).is_none()
        || serde_json::from_value::<analysis::AnalysisCoverage>(candidate.coverage.clone()).is_err()
    {
        store
            .quarantine(candidate.receipt, candidate.version)
            .await
            .map_err(|_| DeviceError::Unavailable)?;
        return Ok(None);
    }
    let cancelled = resource.cancelled.clone();
    let read = crate::device::resources::READS
        .acquire()
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let digest = tauri::async_runtime::spawn_blocking(move || {
        let _read = read;
        resource.digest()
    })
    .await
    .map_err(|_| DeviceError::Unavailable)?;
    let Ok(digest) = digest else {
        return Ok(None);
    };
    if digest != candidate.digest {
        store
            .record_changed_digest(candidate.version, digest, cancelled)
            .await
            .map_err(|_| DeviceError::Unavailable)?;
        return Ok(None);
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(DeviceError::ScopeInactive);
    }
    device.catalog_resource(scope, file_id)?;
    Ok(Some(candidate))
}

const MAX_CACHE_FILES: usize = 16;
const MAX_CACHE_READ_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedPage {
    entries: Vec<CachedFile>,
    examined: usize,
}

#[tauri::command]
pub async fn load_file_analysis_cache(
    window: WebviewWindow,
    request: CachedRequest,
) -> Result<CachedPage, DeviceError> {
    if window.label() != "main"
        || request.file_ids.is_empty()
        || request.file_ids.len() > MAX_CACHE_FILES
    {
        return Err(DeviceError::PermissionDenied);
    }
    let scope = Uuid::parse_str(&request.scope_id).map_err(|_| DeviceError::InvalidRequest)?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_live_for_scope(scope)
    {
        return Err(DeviceError::Busy);
    }
    let gate = window.state::<CacheGate>();
    let _permit = gate
        .concurrent
        .try_acquire()
        .map_err(|_| DeviceError::Busy)?;
    let mut results = Vec::new();
    let mut bytes = 0;
    let mut examined = 0;
    let mut read_bytes = 0;
    let device = window.state::<DeviceState>();
    for file_id in request.file_ids {
        let cost = device
            .catalog_resource(&request.scope_id, file_id)?
            .digest_budget();
        if read_bytes + cost > MAX_CACHE_READ_BYTES {
            break;
        }
        read_bytes += cost;
        if let Some(mut stored) = verified_result(
            &window,
            &request.scope_id,
            file_id,
            request.image_mode,
            None,
        )
        .await?
        {
            if stored.published {
                stored.result = crate::analysis::progress::project(stored.result);
            }
            let entry = CachedFile { file_id, stored };
            bytes += serde_json::to_vec(&entry)
                .map_err(|_| DeviceError::Unavailable)?
                .len()
                + 1;
            if bytes > 512 * 1024 - 2 {
                break;
            }
            if !entry.stored.published {
                let grant = device
                    .catalog_resource(&request.scope_id, file_id)?
                    .cancelled;
                let mut staged = gate.staged.lock().unwrap();
                let now = Instant::now();
                staged.retain(|_, recovery| {
                    recovery.until > now && !recovery.grant.load(Ordering::Acquire)
                });
                if staged.len() >= 64 && !staged.contains_key(&entry.stored.receipt) {
                    break;
                }
                staged.insert(
                    entry.stored.receipt,
                    Recovery {
                        file: file_id,
                        mode: request.image_mode,
                        grant,
                        until: now + Duration::from_secs(30),
                    },
                );
            }
            results.push(entry);
        }
        examined += 1;
    }
    Ok(CachedPage {
        entries: results,
        examined,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishRequest {
    #[serde(default)]
    image_mode: ImageMode,
    scope_id: String,
    file_id: Uuid,
    receipt: Uuid,
    accepted: bool,
}

#[tauri::command]
pub async fn validate_recovered_file_analysis(
    window: WebviewWindow,
    request: PublishRequest,
) -> Result<bool, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let gate = window.state::<CacheGate>();
    let _permit = gate
        .concurrent
        .try_acquire()
        .map_err(|_| DeviceError::Busy)?;
    let grant = window
        .state::<DeviceState>()
        .catalog_resource(&request.scope_id, request.file_id)?;
    let issued = gate
        .staged
        .lock()
        .unwrap()
        .remove(&request.receipt)
        .is_some_and(|recovery| {
            recovery.until > Instant::now()
                && recovery.file == request.file_id
                && recovery.mode == request.image_mode
                && Arc::ptr_eq(&recovery.grant, &grant.cancelled)
        });
    if !issued {
        return Ok(false);
    }
    let Some(candidate) = verified_result(
        &window,
        &request.scope_id,
        request.file_id,
        request.image_mode,
        Some(request.receipt),
    )
    .await?
    else {
        return Ok(false);
    };
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    storage
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?
        .publish(
            request.receipt,
            candidate.version,
            request.accepted,
            grant.cancelled,
        )
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub async fn file_analysis_usage(
    window: WebviewWindow,
) -> Result<persistence::runs::UsageSummary, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    storage
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?
        .usage_summary()
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CandidateRequest {
    scope_id: String,
    file_ids: Vec<Uuid>,
    #[serde(default)]
    image_mode: ImageMode,
}

#[tauri::command]
pub async fn file_analysis_cache_candidates(
    window: WebviewWindow,
    request: CandidateRequest,
) -> Result<Vec<Uuid>, DeviceError> {
    if window.label() != "main" || request.file_ids.is_empty() || request.file_ids.len() > 256 {
        return Err(DeviceError::PermissionDenied);
    }
    let gate = window.state::<CacheGate>();
    let _permit = gate
        .concurrent
        .try_acquire()
        .map_err(|_| DeviceError::Busy)?;
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage.as_ref().map_err(|_| DeviceError::Unavailable)?;
    let device = window.state::<DeviceState>();
    let (workspace, files) = device.cached_listing_keys(&request.scope_id, &request.file_ids)?;
    let keys = store
        .candidate_objects(
            workspace,
            file::PROVIDER,
            &file::CONFIG.model,
            &file::CONFIG.name,
            file::CONFIG.pipeline_revision,
            if request.image_mode == ImageMode::Original {
                "originalImage"
            } else {
                "preparedImage"
            },
            files.iter().map(|(_, key)| key.clone()).collect(),
        )
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    Ok(files
        .into_iter()
        .filter_map(|(id, key)| keys.contains(&key).then_some(id))
        .collect())
}
