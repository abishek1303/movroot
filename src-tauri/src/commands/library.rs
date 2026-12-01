use crate::{
    device::{DeviceError, DeviceState, Selection},
    persistence::{
        Error, Store,
        library::{FileRow, Page, SourceRow},
    },
};
use serde::Deserialize;
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct LibraryDevice(pub DeviceState);

pub(crate) fn scoped(window: &WebviewWindow, scope: &str) -> DeviceState {
    let library = window.state::<LibraryDevice>();
    if library.0.owns_scope(scope) {
        library.0.clone()
    } else {
        window.state::<DeviceState>().inner().clone()
    }
}

fn store(window: &WebviewWindow) -> Result<Store, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    window
        .state::<Result<Store, Error>>()
        .as_ref()
        .cloned()
        .map_err(|_| DeviceError::Unavailable)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct List {
    query: String,
    offset: i64,
    workspace: Option<Uuid>,
}

#[tauri::command]
pub(crate) async fn list_library_files(
    window: WebviewWindow,
    request: List,
) -> Result<Page<FileRow>, DeviceError> {
    if request.offset < 0 || request.query.len() > 1024 {
        return Err(DeviceError::InvalidRequest);
    }
    store(&window)?
        .library_files(
            request.query,
            request.workspace.map(|id| id.to_string()),
            request.offset,
        )
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) async fn list_library_sources(
    window: WebviewWindow,
    request: List,
) -> Result<Page<SourceRow>, DeviceError> {
    if request.offset < 0 || request.query.len() > 1024 || request.workspace.is_some() {
        return Err(DeviceError::InvalidRequest);
    }
    store(&window)?
        .library_sources(request.query, request.offset)
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) async fn register_library_scope(
    window: WebviewWindow,
    scope_id: Uuid,
) -> Result<(), DeviceError> {
    let store = store(&window)?;
    let source = scoped(&window, &scope_id.to_string()).library_registration(scope_id)?;
    store
        .register_library_source(source)
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) async fn reopen_library_source(
    window: WebviewWindow,
    source_id: Uuid,
) -> Result<Selection, DeviceError> {
    let store = store(&window)?;
    let _modal = super::file_analysis::ReviewSlot::acquire()?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_running()
    {
        return Err(DeviceError::Busy);
    }
    let locator = store
        .library_locator(source_id.to_string())
        .await
        .map_err(|_| DeviceError::Unavailable)?
        .ok_or(DeviceError::ScopeInactive)?;
    let device = window.state::<LibraryDevice>().0.clone();
    tauri::async_runtime::spawn_blocking(move || device.reopen_library(locator))
        .await
        .map_err(|_| DeviceError::Unavailable)?
}

#[tauri::command]
pub(crate) async fn remove_library_source(
    window: WebviewWindow,
    source_id: Uuid,
) -> Result<(), DeviceError> {
    let store = store(&window)?;
    let _modal = super::file_analysis::ReviewSlot::acquire()?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_running()
    {
        return Err(DeviceError::Busy);
    }
    let auxiliary = window.state::<LibraryDevice>();
    auxiliary.0.reset_library_scope()?;
    store
        .remove_library_source(source_id.to_string())
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) async fn release_spending_limit(
    window: WebviewWindow,
    value: Option<i64>,
) -> Result<i64, DeviceError> {
    if value.is_some_and(|value| !(0..=9_007_199_254_740_991).contains(&value)) {
        return Err(DeviceError::InvalidRequest);
    }
    store(&window)?
        .write(move |db| {
            if let Some(value) = value {
                db.execute("UPDATE release_preferences SET spending_limit=?1", [value])?;
            }
            Ok(db.query_row(
                "SELECT spending_limit FROM release_preferences",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    id: Uuid,
    version: Uuid,
    result: Uuid,
}

#[tauri::command]
pub(crate) async fn library_file_details(
    window: WebviewWindow,
    request: Item,
) -> Result<serde_json::Value, DeviceError> {
    let evidence = store(&window)?
        .current_file(request.id, request.version, request.result, false)
        .await
        .map_err(|_| DeviceError::Unavailable)?
        .ok_or(DeviceError::ResourceChanged)?;
    let strings = |key: &str| {
        evidence.semantic[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(ToOwned::to_owned))
            .collect::<Vec<_>>()
    };
    Ok(serde_json::json!({
        "summary": evidence.semantic["summary"].as_str().unwrap_or_default(),
        "category": evidence.semantic["semanticType"].as_str().unwrap_or_default(),
        "observations": strings("observations"),
        "tags": strings("tags"),
        "parents": evidence.parents,
        "workspace": evidence.workspace,
    }))
}

#[tauri::command]
pub(crate) async fn library_file_action(
    window: WebviewWindow,
    request: Item,
    action: crate::device::search::Action,
) -> Result<(), DeviceError> {
    if matches!(action, crate::device::search::Action::Preview) {
        return Err(DeviceError::InvalidRequest);
    }
    let storage = store(&window)?;
    let item = storage
        .current_file(request.id, request.version, request.result, false)
        .await
        .map_err(|_| DeviceError::Unavailable)?
        .ok_or(DeviceError::ResourceChanged)?;
    super::search::perform_action(window, &storage, item, action)
        .await
        .map(|_| ())
}

#[derive(serde::Serialize)]
pub(crate) struct RestoredWorkspace {
    checkpoint: crate::persistence::library::WorkspaceCheckpoint,
    selection: Option<Selection>,
}

#[tauri::command]
pub(crate) async fn restore_active_workspace(
    window: WebviewWindow,
) -> Result<Option<RestoredWorkspace>, DeviceError> {
    let store = store(&window)?;
    let _modal = super::file_analysis::ReviewSlot::acquire()?;
    let Some((checkpoint, locator)) = store
        .current_workspace()
        .await
        .map_err(|_| DeviceError::Unavailable)?
    else {
        return Ok(None);
    };
    let device = window.state::<DeviceState>().inner().clone();
    let selection = tauri::async_runtime::spawn_blocking(move || device.restore_workspace(locator))
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let selection = match selection {
        Ok(selection) => Some(selection),
        Err(DeviceError::Busy | DeviceError::ScopeInactive | DeviceError::Cancelled) => {
            return Err(DeviceError::ScopeInactive);
        }
        Err(_) => None,
    };
    Ok(Some(RestoredWorkspace {
        checkpoint,
        selection,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SyncOutcome {
    Synced,
    Partial,
    Unavailable,
    NeedsAttention,
}

#[tauri::command]
pub(crate) async fn record_library_sync(
    window: WebviewWindow,
    source_id: Uuid,
    outcome: SyncOutcome,
) -> Result<(), DeviceError> {
    let status = match outcome {
        SyncOutcome::Synced => "Synced",
        SyncOutcome::Partial => "Partial scan",
        SyncOutcome::Unavailable => "Unavailable",
        SyncOutcome::NeedsAttention => "Needs attention",
    };
    store(&window)?
        .record_source_sync(source_id.to_string(), status)
        .await
        .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) async fn refresh_library_watch(window: WebviewWindow) -> Result<(), DeviceError> {
    let locations = store(&window)?
        .watch_locations()
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    tauri::async_runtime::spawn_blocking(move || {
        window
            .state::<crate::device::watch::LibraryWatch>()
            .refresh(locations);
    })
    .await
    .map_err(|_| DeviceError::Unavailable)
}

#[tauri::command]
pub(crate) fn library_changes(window: WebviewWindow) -> Result<bool, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    Ok(window
        .state::<crate::device::watch::LibraryWatch>()
        .take_changes())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceSelection {
    scope_id: Uuid,
    generation: Uuid,
    selected: Option<Vec<Uuid>>,
}

#[tauri::command]
pub(crate) async fn workspace_selection(
    window: WebviewWindow,
    request: WorkspaceSelection,
) -> Result<Option<Vec<Uuid>>, DeviceError> {
    let storage = store(&window)?;
    let device = window.state::<DeviceState>();
    let workspace = device.catalog_workspace(&request.scope_id.to_string())?;
    if let Some(selected) = request.selected {
        let (_, resources) =
            device.scoped_selection(request.scope_id, request.generation, &selected)?;
        let keys: Vec<_> = resources
            .into_iter()
            .map(|resource| resource.object)
            .collect();
        let payload = serde_json::to_string(&keys).map_err(|_| DeviceError::Unavailable)?;
        storage
            .write(move |db| {
                db.execute(
                    "INSERT INTO workspace_selections VALUES (?1,?2)
                 ON CONFLICT(workspace_id) DO UPDATE SET object_keys=excluded.object_keys",
                    rusqlite::params![workspace, payload],
                )?;
                Ok(())
            })
            .await
            .map_err(|_| DeviceError::Unavailable)?;
        return Ok(None);
    }
    let keys: Option<String> = storage
        .read(move |db| {
            use rusqlite::OptionalExtension;
            Ok(db
                .query_row(
                    "SELECT object_keys FROM workspace_selections WHERE workspace_id=?1",
                    [workspace],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let Some(keys) = keys else {
        return Ok(None);
    };
    let keys: std::collections::HashSet<Vec<u8>> =
        serde_json::from_str(&keys).map_err(|_| DeviceError::Unavailable)?;
    let ids = device.listing_files(request.scope_id, request.generation)?;
    let (_, resources) = device.scoped_selection(request.scope_id, request.generation, &ids)?;
    Ok(Some(
        resources
            .into_iter()
            .filter(|resource| keys.contains(&resource.object))
            .map(|resource| resource.file_id())
            .collect(),
    ))
}
