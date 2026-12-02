use crate::device::{DeviceError, DeviceState, Selection};
use serde::Deserialize;
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClearRequest {
    scope_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectRequest {
    workspace_id: Option<uuid::Uuid>,
    #[serde(default)]
    files: bool,
    #[serde(default)]
    library: bool,
}

#[tauri::command]
pub async fn select_device_scope(
    window: WebviewWindow,
    request: SelectRequest,
) -> Result<Selection, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    if request.files && request.workspace_id.is_some() {
        return Err(DeviceError::InvalidRequest);
    }
    let expected = if let Some(id) = request.workspace_id {
        let store = window.state::<Result<crate::persistence::Store, crate::persistence::Error>>();
        Some(
            store
                .as_ref()
                .as_ref()
                .map_err(|_| DeviceError::Unavailable)?
                .search_root(id)
                .await
                .map_err(|_| DeviceError::Unavailable)?
                .ok_or(DeviceError::ScopeInactive)?,
        )
    } else {
        None
    };
    let app = window.app_handle().clone();
    let modal = super::file_analysis::ReviewSlot::acquire()?;
    let device = if request.library {
        app.state::<super::library::LibraryDevice>().0.clone()
    } else {
        app.state::<DeviceState>().inner().clone()
    };
    let worker_device = device.clone();
    let ticket = device.begin_picker()?;
    let worker_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _modal = modal;
        let app = worker_app;
        let mut picker = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_can_create_directories(false);
        if !request.library && !request.files && request.workspace_id.is_none() {
            picker = picker.set_title("Choose a folder to analyze and sync with Library");
        }
        let device = worker_device;
        let selected = if request.files {
            picker
                .blocking_pick_files()
                .map(|paths| {
                    paths
                        .into_iter()
                        .map(|path| {
                            path.into_path()
                                .map_err(|_| DeviceError::UnsupportedResource)
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()
                .and_then(|paths| device.finish_files_picker(ticket, paths))
        } else {
            let path = picker
                .blocking_pick_folder()
                .and_then(|path| path.into_path().ok());
            device.finish_matching_picker(ticket, path, expected.as_deref())
        };
        if selected.is_err() {
            device.abandon_picker(ticket);
        }
        let selected = selected?;

        Ok(selected)
    })
    .await;
    result.unwrap_or_else(|_| {
        device.abandon_picker(ticket);
        Err(DeviceError::Unavailable)
    })
}

#[tauri::command]
pub async fn clear_device_scope(
    window: WebviewWindow,
    request: ClearRequest,
) -> Result<(), DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let device = super::library::scoped(&window, &request.scope_id);
    device.clear(&request.scope_id)?;
    if let Ok(scope) = uuid::Uuid::parse_str(&request.scope_id) {
        window
            .state::<crate::analysis::run::Registry>()
            .revoke(Some(scope));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperationRequest {
    scope_id: String,
    request_id: u32,
}

#[tauri::command]
pub async fn discover_device_files(
    window: WebviewWindow,
    request: OperationRequest,
    on_progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<crate::device::Discovery, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let on_progress = on_progress
        .map(|id| id.channel_on::<_, crate::device::DiscoveryBatch>(window.as_ref().clone()));
    let library = window
        .state::<super::library::LibraryDevice>()
        .0
        .owns_scope(&request.scope_id);
    let device = super::library::scoped(&window, &request.scope_id);
    let read = if library {
        Some(window.state::<DeviceState>().mutation_read_lease()?)
    } else {
        None
    };
    let Some(work) = device.start(&request.scope_id, request.request_id, None)? else {
        return Ok(crate::device::Discovery::cancelled());
    };
    if let Ok(scope) = uuid::Uuid::parse_str(&request.scope_id) {
        window
            .state::<crate::analysis::run::Registry>()
            .drain_scope(scope)
            .await;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let store = window.state::<Result<crate::persistence::Store, crate::persistence::Error>>();
        let _read = read;
        if library {
            let mut result = device.reconcile_discovery(work, Some(&store), false, None)?;
            if let (Some(workspace), Some(generation), Ok(id), Ok(store)) = (
                result.workspace_id.as_ref(),
                result.generation,
                uuid::Uuid::parse_str(&request.scope_id),
                store.inner(),
            ) {
                let exclusions =
                    tauri::async_runtime::block_on(store.exclusions(workspace.clone()))
                        .map_err(|_| DeviceError::Unavailable)?;
                if exclusions.has_analysis_exclusions() {
                    let ids = device.listing_files(id, generation)?;
                    let (_, sources) = device.scoped_selection(id, generation, &ids)?;
                    result.eligible_file_count = Some(
                        sources
                            .iter()
                            .filter(|source| !exclusions.blocks_analysis(source))
                            .count(),
                    );
                }
            }
            Ok(result)
        } else {
            let mut publish = |batch| {
                if let Some(channel) = &on_progress {
                    let _ = channel.send(batch);
                }
            };
            let progress = on_progress
                .as_ref()
                .map(|_| &mut publish as &mut dyn FnMut(_));
            device.reconcile_discovery(work, Some(&store), true, progress)
        }
    })
    .await
    .map_err(|_| DeviceError::Unavailable)?
}

#[tauri::command]
pub fn cancel_device_operation(
    window: WebviewWindow,
    request: OperationRequest,
) -> Result<(), DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    super::library::scoped(&window, &request.scope_id).cancel(&request.scope_id, request.request_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRequest {
    scope_id: String,
    request_id: u32,
    file_id: String,
    max_bytes: usize,
}

#[tauri::command]
pub async fn read_device_file(
    window: WebviewWindow,
    request: ReadRequest,
) -> Result<tauri::ipc::Response, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    if !(1..=crate::device::MAX_READ_BYTES).contains(&request.max_bytes) {
        return Err(DeviceError::LimitExceeded);
    }
    let work = window
        .state::<DeviceState>()
        .start(
            &request.scope_id,
            request.request_id,
            Some(&request.file_id),
        )?
        .ok_or(DeviceError::Cancelled)?;
    let read = crate::device::resources::READS
        .acquire()
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _read = read;
        window
            .state::<DeviceState>()
            .run_read(
                work,
                request.max_bytes,
                crate::device::ReadMode::ImagePreview,
            )
            .map(tauri::ipc::Response::new)
    })
    .await
    .map_err(|_| DeviceError::Unavailable)?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListingRequest {
    scope_id: String,
    generation: uuid::Uuid,
    offset: usize,
}

#[tauri::command]
pub fn read_device_listing_page(
    window: WebviewWindow,
    request: ListingRequest,
) -> Result<crate::device::ListingPage, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    super::library::scoped(&window, &request.scope_id).listing_page(
        &request.scope_id,
        request.generation,
        request.offset,
    )
}
