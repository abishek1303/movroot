use crate::{
    analysis::{
        progress::Binding,
        run::{self, Active, Packet, Registry},
    },
    device::{DeviceError, DeviceState, analysis::ImageMode},
    inference::State,
    persistence::{Error, Store},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Start {
    session_id: Uuid,
    scope_id: Uuid,
    listing_generation: Uuid,
    start_request_id: u32,
    budget_nanos: i64,
    image_mode: ImageMode,
    parent_run_id: Option<Uuid>,
    #[serde(default, deserialize_with = "selection")]
    retry_ids: Vec<Uuid>,
    #[serde(deserialize_with = "selection")]
    file_ids: Vec<Uuid>,
    #[serde(default)]
    whole_source: bool,
    #[serde(default)]
    fresh_scan: bool,
}

pub(crate) fn selection<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Uuid>, D::Error> {
    struct Selection;
    impl<'de> serde::de::Visitor<'de> for Selection {
        type Value = Vec<Uuid>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("file IDs")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut ids = Vec::new();
            while let Some(id) = seq.next_element()? {
                ids.push(id);
            }
            Ok(ids)
        }
    }
    deserializer.deserialize_seq(Selection)
}

#[tauri::command]
pub(crate) fn file_analysis_session(window: WebviewWindow) -> Result<Uuid, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    window
        .state::<State>()
        .page_session()
        .ok_or(DeviceError::ScopeInactive)
}

fn lookup(window: &WebviewWindow, binding: Binding) -> Result<Arc<Active>, DeviceError> {
    if file_analysis_session(window.clone())? != binding.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    super::library::scoped(&window, &binding.scope_id.to_string()).with_listing(
        binding.scope_id,
        binding.listing_generation,
        || (),
    )?;
    window.state::<Registry>().get(binding)
}

#[tauri::command]
pub(crate) async fn start_file_analysis_run(
    window: WebviewWindow,
    request: Start,
) -> Result<Binding, DeviceError> {
    if file_analysis_session(window.clone())? != request.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    if window
        .state::<Registry>()
        .start_cancelled(run::StartCancellation {
            session_id: request.session_id,
            scope_id: request.scope_id,
            listing_generation: request.listing_generation,
            start_request_id: request.start_request_id,
        })
    {
        return Err(DeviceError::Cancelled);
    }
    if (request.file_ids.is_empty() != request.whole_source) || request.budget_nanos < 0 {
        return Err(DeviceError::InvalidRequest);
    }
    let storage = window.state::<Result<Store, Error>>();
    let store = storage
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?
        .clone();
    let _device_read = window.state::<DeviceState>().mutation_read_lease()?;
    let device = super::library::scoped(&window, &request.scope_id.to_string());
    let background = window
        .state::<super::library::LibraryDevice>()
        .0
        .owns_scope(&request.scope_id.to_string());
    if request.fresh_scan && (background || request.parent_run_id.is_some()) {
        return Err(DeviceError::PermissionDenied);
    }
    if request.whole_source && (request.parent_run_id.is_some() || !request.retry_ids.is_empty()) {
        return Err(DeviceError::PermissionDenied);
    }
    let full_selection = request
        .whole_source
        .then(|| device.listing_files(request.scope_id, request.listing_generation))
        .transpose()?;
    let file_ids = full_selection.as_deref().unwrap_or(&request.file_ids);
    let slot = super::file_analysis::ReviewSlot::acquire()?;
    let (_, mut sources) =
        device.scoped_selection(request.scope_id, request.listing_generation, file_ids)?;
    let workspace = device.catalog_workspace(&request.scope_id.to_string())?;
    let exclusions = store
        .exclusions(workspace)
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    sources.retain(|source| !exclusions.blocks_analysis(source));
    let mut retry: std::collections::HashSet<_> = request.retry_ids.iter().copied().collect();
    if !retry.is_empty() {
        let selected: std::collections::HashSet<_> = file_ids.iter().copied().collect();
        if retry.len() != request.retry_ids.len() || !retry.is_subset(&selected) {
            return Err(DeviceError::InvalidRequest);
        }
        let eligible: std::collections::HashSet<_> =
            sources.iter().map(|source| source.file_id()).collect();
        retry.retain(|id| eligible.contains(id));
    }
    let binding = Binding {
        session_id: request.session_id,
        scope_id: request.scope_id,
        listing_generation: request.listing_generation,
        run_id: Uuid::new_v4(),
    };
    let hash =
        Sha256::digest(serde_json::to_vec(&request).map_err(|_| DeviceError::InvalidRequest)?)
            .into();
    let (active, new) =
        device.with_listing(binding.scope_id, binding.listing_generation, || {
            window
                .state::<Registry>()
                .register(binding, request.start_request_id, hash)
        })??;
    let binding = active.binding;
    drop(slot);
    if new {
        if !background {
            let remembered = async {
                let source = device.library_registration(binding.scope_id)?;
                store
                    .remember_library_read_scope(source)
                    .await
                    .map_err(|_| DeviceError::Unavailable)
            }
            .await;
            if let Err(error) = remembered {
                active.finish(Some("persistenceUnavailable"));
                return Err(error);
            }
        }
        tauri::async_runtime::spawn(run::coordinate(
            window,
            device,
            background.then_some(_device_read),
            active,
            store,
            sources,
            request.image_mode,
            request.budget_nanos,
            request.parent_run_id,
            retry,
            request.fresh_scan,
        ));
    }
    Ok(binding)
}

#[tauri::command]
pub(crate) async fn file_analysis_run_updates(
    window: WebviewWindow,
    binding: Binding,
    after_sequence: u32,
) -> Result<Packet, DeviceError> {
    let active = lookup(&window, binding)?;
    let usage = if active.claim_usage_sample() {
        match window.state::<Result<Store, Error>>().inner() {
            Ok(store) => store.usage_summary().await.ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    lookup(&window, binding)?;
    let mut packet = active.updates(after_sequence);
    packet.usage = usage;
    Ok(packet)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verdict {
    receipt: Uuid,
    accepted: bool,
}

#[tauri::command]
pub(crate) fn validate_file_analysis_results(
    window: WebviewWindow,
    binding: Binding,
    verdicts: Vec<Verdict>,
) -> Result<Vec<bool>, DeviceError> {
    let mut unique = std::collections::HashSet::new();
    if verdicts.len() > 8
        || verdicts
            .iter()
            .any(|verdict| !unique.insert(verdict.receipt))
    {
        return Err(DeviceError::InvalidRequest);
    }
    let active = lookup(&window, binding)?;
    Ok(verdicts
        .into_iter()
        .map(|v| active.verdict(v.receipt, v.accepted))
        .collect())
}

#[tauri::command]
pub(crate) fn cancel_file_analysis_run(
    window: WebviewWindow,
    binding: Option<Binding>,
    start: Option<run::StartCancellation>,
) -> Result<(), DeviceError> {
    match (binding, start) {
        (Some(binding), None) => lookup(&window, binding)?.stop("cancelled"),
        (None, Some(start)) => {
            if file_analysis_session(window.clone())? != start.session_id {
                return Err(DeviceError::ScopeInactive);
            }
            window.state::<Registry>().cancel_start(start);
        }
        _ => return Err(DeviceError::InvalidRequest),
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ContinuationRequest {
    session_id: Uuid,
    scope_id: Uuid,
    listing_generation: Uuid,
    parent_run_id: Uuid,
    cursor: Option<usize>,
}

#[tauri::command]
pub(crate) async fn preview_file_analysis_continuation(
    window: WebviewWindow,
    request: ContinuationRequest,
) -> Result<serde_json::Value, DeviceError> {
    if file_analysis_session(window.clone())? != request.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    let device = window.state::<DeviceState>();
    let ids = device.listing_files(request.scope_id, request.listing_generation)?;
    let (_, sources) =
        device.scoped_selection(request.scope_id, request.listing_generation, &ids)?;
    let workspace = device.catalog_workspace(&request.scope_id.to_string())?;
    let store = window.state::<Result<Store, Error>>();
    let members = store
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?
        .continuation(request.parent_run_id, workspace)
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let sources: std::collections::HashMap<_, _> = sources
        .into_iter()
        .map(|source| (source.object.clone(), source))
        .collect();
    let cursor = request.cursor.unwrap_or_default();
    let count = members.len();
    let rows: Vec<_> = members.into_iter().skip(cursor).take(64).map(|member| {
        let source = sources.get(&member.object);
        let file_id = source.filter(|source| source.stamp == member.stamp && (member.not_prepared || member.digest.is_some()))
            .map(|source| source.file_id());
        serde_json::json!({"name":member.name, "fileId":file_id,
            "status": if file_id.is_some() { "eligible" } else if source.is_some() { "changed" } else { "missing" }})
    }).collect();
    device.with_listing(request.scope_id, request.listing_generation, || ())?;
    Ok(
        serde_json::json!({"rows":rows, "next":(cursor.saturating_add(64) < count).then_some(cursor.saturating_add(64))}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Detail {
    session_id: Uuid,
    scope_id: Uuid,
    listing_generation: Uuid,
    file_id: Uuid,
    receipt: Uuid,
    image_mode: ImageMode,
}

#[tauri::command]
pub(crate) async fn get_file_analysis_result(
    window: WebviewWindow,
    request: Detail,
) -> Result<serde_json::Value, DeviceError> {
    if file_analysis_session(window.clone())? != request.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    let device = window.state::<DeviceState>();
    device.with_listing(request.scope_id, request.listing_generation, || ())?;
    let cache = window.state::<super::file_analysis::CacheGate>();
    let _permit = cache
        .concurrent
        .try_acquire()
        .map_err(|_| DeviceError::Busy)?;
    let result = super::file_analysis::verified_result(
        &window,
        &request.scope_id.to_string(),
        request.file_id,
        request.image_mode,
        Some(request.receipt),
    )
    .await?
    .filter(|result| result.published)
    .ok_or(DeviceError::ResourceChanged)?;
    device.with_listing(request.scope_id, request.listing_generation, || ())?;
    if file_analysis_session(window.clone())? != request.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    Ok(result.result)
}
