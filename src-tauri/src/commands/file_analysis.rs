use crate::{
    analysis as coordinator,
    device::{
        DeviceError, DeviceState,
        analysis::{self, ImageMode},
    },
    inference::{Failure, State, file, transport},
    persistence::{self, runs::RunEnd},
};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
use uuid::Uuid;

fn authorize(window: &WebviewWindow, session: Uuid) -> Result<(), DeviceError> {
    if window.label() != "main" || !window.state::<State>().matches_session(session) {
        return Err(DeviceError::PermissionDenied);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareRequest {
    session_id: Uuid,
    scope_id: String,
    request_id: u32,
    file_ids: Vec<Uuid>,
    #[serde(default)]
    image_mode: ImageMode,
}

fn expire(window: WebviewWindow, id: Uuid, delay: std::time::Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        if window.state::<DeviceState>().discard_analysis(id, true)
            && let Ok(store) = window
                .state::<Result<persistence::Store, persistence::Error>>()
                .inner()
        {
            let _ = store.close_run(id, RunEnd::Interrupted).await;
        }
    });
}

#[tauri::command]
pub async fn prepare_file_analysis(
    window: WebviewWindow,
    request: PrepareRequest,
) -> Result<analysis::Manifest, DeviceError> {
    authorize(&window, request.session_id)?;
    let worker = window.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        worker.state::<DeviceState>().prepare_analysis(
            &request.scope_id,
            request.request_id,
            request.session_id,
            request.file_ids,
            request.image_mode,
        )
    })
    .await
    .map_err(|_| DeviceError::Unavailable)??;
    expire(window, result.plan_id, analysis::REVIEW_TIME);
    Ok(result)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanRequest {
    session_id: Uuid,
    plan_id: Uuid,
    budget: Option<i64>,
    #[serde(default)]
    cancelled: bool,
}

static REVIEW_OPEN: AtomicBool = AtomicBool::new(false);

struct ReviewSlot;

impl ReviewSlot {
    fn acquire() -> Result<Self, DeviceError> {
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

#[tauri::command]
pub async fn approve_file_analysis(
    window: WebviewWindow,
    request: PlanRequest,
) -> Result<bool, DeviceError> {
    authorize(&window, request.session_id)?;
    let budget = request.budget.unwrap_or(coordinator::POLICY.default_budget);
    if !coordinator::POLICY.budgets.contains(&budget) {
        return Err(DeviceError::InvalidRequest);
    }
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage.as_ref().map_err(|_| DeviceError::Unavailable)?;
    let device = window.state::<DeviceState>();
    let slot = ReviewSlot::acquire()?;
    let submission = device.open_review(request.plan_id, request.session_id)?;
    let preference_path = window
        .path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("meta-file-submission-v1"));
    let acknowledged = preference_path
        .as_deref()
        .is_some_and(acknowledged_submission);
    let accepted = if submission.requires_confirmation(acknowledged) {
        confirm_submission(&window, submission, acknowledged, slot).await
    } else {
        true
    };
    authorize(&window, request.session_id)?;
    let approved = device.finish_review(request.plan_id, request.session_id, accepted)?;
    if approved
        && !acknowledged
        && let Some(path) = preference_path.as_deref()
    {
        // A failed write requires first-use confirmation again on the next request.
        let _ = remember_submission(path);
    }
    if approved {
        let initialized =
            coordinator::bind_run(&device, store, request.plan_id, request.session_id, budget)
                .await;
        if let Err(error) = initialized {
            device.discard_analysis(request.plan_id, false);
            return Err(error);
        }
        expire(window.clone(), request.plan_id, analysis::APPROVED_TIME);
    }
    Ok(approved)
}

// Bump the acknowledgement when the provider or ordinary representations change.
const SUBMISSION_ACK: &[u8] = b"meta-model-api:prepared-images-and-text:v1";

fn acknowledged_submission(path: &Path) -> bool {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(SUBMISSION_ACK.len() as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .is_ok()
        && bytes == SUBMISSION_ACK
}

fn remember_submission(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, SUBMISSION_ACK)
}

async fn confirm_submission(
    window: &WebviewWindow,
    submission: analysis::Submission,
    acknowledged: bool,
    slot: ReviewSlot,
) -> bool {
    let mut message = if acknowledged {
        "This selection includes original files that will be sent to Meta Model API. Processing may incur API charges.".to_owned()
    } else {
        "Allow Movroot to send selected file content to Meta Model API when you choose Analyze? Standard submissions are locally re-encoded images and normalized text (sometimes excerpts). Processing may incur API charges. Movroot asks before sending original files, and folder discovery stays local.".to_owned()
    };
    if submission.original_images {
        message.push_str("\n\nThis batch includes original images, which can contain embedded metadata such as location.");
    }
    if submission.original_pdfs {
        message.push_str("\n\nThis batch includes original PDFs, which can contain embedded metadata and hidden content. Page coverage is uncertain.");
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    window.dialog().message(message)
        .title(if acknowledged { "Send original files?" } else { "Allow external analysis?" })
        .parent(window)
        .buttons(MessageDialogButtons::OkCancelCustom("Allow and analyze".into(), "Cancel".into()))
        .show_with_result(move |result| {
            let _slot = slot;
            let accepted = matches!(result, MessageDialogResult::Ok)
                || matches!(result, MessageDialogResult::Custom(ref label) if label == "Allow and analyze");
            let _ = send.send(accepted);
        });
    tokio::time::timeout(analysis::REVIEW_TIME, receive)
        .await
        .is_ok_and(|result| result.unwrap_or(false))
}

#[tauri::command]
pub async fn discard_file_analysis(
    window: WebviewWindow,
    request: PlanRequest,
) -> Result<(), DeviceError> {
    authorize(&window, request.session_id)?;
    let discarded = window
        .state::<DeviceState>()
        .discard_analysis(request.plan_id, false);
    if discarded
        && let Ok(store) = window
            .state::<Result<persistence::Store, persistence::Error>>()
            .inner()
    {
        store
            .close_run(
                request.plan_id,
                if request.cancelled {
                    RunEnd::Cancelled
                } else {
                    RunEnd::Finished
                },
            )
            .await
            .map_err(|_| DeviceError::Unavailable)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileRequest {
    session_id: Uuid,
    request_id: u32,
    plan_id: Uuid,
    file_id: Uuid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReply {
    dispatched: bool,
    reply: Option<transport::Reply>,
    error: Option<Failure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate: Option<serde_json::Value>,
}

#[tauri::command]
pub async fn infer_muse_ember_file(window: WebviewWindow, request: FileRequest) -> FileReply {
    // A renderer disappearing can abandon its IPC reply without dropping the ledger worker.
    let worker = tauri::async_runtime::spawn(async move {
        let mut dispatched = false;
        let result = infer(&window, request, &mut dispatched).await;
        (dispatched, result)
    });
    let (dispatched, result) = worker
        .await
        .unwrap_or_else(|_| (true, Err(Failure::new("persistenceUnavailable"))));
    match result {
        Ok(coordinator::Outcome {
            reply,
            receipt,
            candidate,
        }) => FileReply {
            dispatched,
            reply: Some(reply),
            error: None,
            receipt,
            candidate,
        },
        Err(error) => FileReply {
            dispatched,
            reply: None,
            error: Some(error),
            receipt: None,
            candidate: None,
        },
    }
}

async fn infer(
    window: &WebviewWindow,
    request: FileRequest,
    dispatched: &mut bool,
) -> Result<coordinator::Outcome, Failure> {
    authorize(window, request.session_id).map_err(coordinator::device_error)?;
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage
        .as_ref()
        .map_err(|_| Failure::new("persistenceUnavailable"))?;
    let client = window.state::<reqwest::Client>();
    coordinator::execute(
        coordinator::Execution {
            device: &window.state::<DeviceState>(),
            inference: &window.state::<State>(),
            store,
            resolve_key: coordinator::resolve_file_key,
            request: coordinator::Request {
                session_id: request.session_id,
                request_id: request.request_id,
                plan_id: request.plan_id,
                file_id: request.file_id,
            },
        },
        dispatched,
        |key, body| async move { transport::send(&client, &key, body).await },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_acknowledgement_requires_exact_current_record() {
        let dir = std::env::temp_dir().join(format!("movroot-submission-{}", Uuid::new_v4()));
        let path = dir.join("meta-file-submission-v1");
        assert!(!acknowledged_submission(&path));
        remember_submission(&path).unwrap();
        assert!(acknowledged_submission(&path));
        std::fs::write(&path, [SUBMISSION_ACK, b"extra"].concat()).unwrap();
        assert!(!acknowledged_submission(&path));
        std::fs::write(&path, b"meta-model-api:outdated").unwrap();
        assert!(!acknowledged_submission(&path));
        std::fs::remove_dir_all(dir).unwrap();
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

pub(crate) struct CacheGate(pub tokio::sync::Semaphore);

async fn verified_result(
    window: &WebviewWindow,
    scope: &str,
    file_id: Uuid,
    mode: ImageMode,
    receipt: Option<Uuid>,
) -> Result<Option<persistence::results::StoredResult>, DeviceError> {
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage.as_ref().map_err(|_| DeviceError::Unavailable)?;
    let device = window.state::<DeviceState>();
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
    let digest = tauri::async_runtime::spawn_blocking(move || resource.digest())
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
    device.catalog_resource(scope, file_id)?;
    Ok(Some(candidate))
}

const MAX_CACHE_FILES: usize = 16;
const MAX_CACHE_READ_BYTES: u64 = 32 * 1024 * 1024;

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
    let gate = window.state::<CacheGate>();
    let _permit = gate.0.try_acquire().map_err(|_| DeviceError::Busy)?;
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
        if let Some(stored) = verified_result(
            &window,
            &request.scope_id,
            file_id,
            request.image_mode,
            None,
        )
        .await?
        {
            let entry = CachedFile { file_id, stored };
            bytes += serde_json::to_vec(&entry)
                .map_err(|_| DeviceError::Unavailable)?
                .len()
                + 1;
            if bytes > 512 * 1024 - 2 {
                break;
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
    scope_id: String,
    file_id: Uuid,
    receipt: Uuid,
    accepted: bool,
}

#[tauri::command]
pub async fn publish_file_analysis(
    window: WebviewWindow,
    request: PublishRequest,
) -> Result<bool, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let gate = window.state::<CacheGate>();
    let _permit = gate.0.try_acquire().map_err(|_| DeviceError::Busy)?;
    let Some(candidate) = verified_result(
        &window,
        &request.scope_id,
        request.file_id,
        ImageMode::Prepared,
        Some(request.receipt),
    )
    .await?
    else {
        return Ok(false);
    };
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let grant = window
        .state::<DeviceState>()
        .catalog_resource(&request.scope_id, request.file_id)?;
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
    #[serde(default)]
    image_mode: ImageMode,
}

#[tauri::command]
pub async fn file_analysis_cache_candidates(
    window: WebviewWindow,
    request: CandidateRequest,
) -> Result<Vec<Uuid>, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let gate = window.state::<CacheGate>();
    let _permit = gate.0.try_acquire().map_err(|_| DeviceError::Busy)?;
    let storage = window.state::<Result<persistence::Store, persistence::Error>>();
    let store = storage.as_ref().map_err(|_| DeviceError::Unavailable)?;
    let device = window.state::<DeviceState>();
    let workspace = device.catalog_workspace(&request.scope_id)?;
    let keys = store
        .candidate_objects(
            workspace.clone(),
            file::PROVIDER,
            &file::CONFIG.model,
            &file::CONFIG.name,
            file::CONFIG.pipeline_revision,
            if request.image_mode == ImageMode::Original {
                "originalImage"
            } else {
                "preparedImage"
            },
        )
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    device.cached_listing_ids(&request.scope_id, &workspace, &keys)
}
