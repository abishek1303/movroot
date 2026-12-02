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
    size: Option<i64>,
}

#[tauri::command]
pub(crate) async fn list_library_files(
    window: WebviewWindow,
    request: List,
) -> Result<Page<FileRow>, DeviceError> {
    let size = request.size.unwrap_or(50);
    if request.offset < 0 || request.query.len() > 1024 || !matches!(size, 10 | 25 | 50) {
        return Err(DeviceError::InvalidRequest);
    }
    store(&window)?
        .library_files(
            request.query,
            request.workspace.map(|id| id.to_string()),
            request.offset,
            size,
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
    let result = tauri::async_runtime::spawn_blocking(move || device.reopen_library(locator))
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    if matches!(result, Err(DeviceError::ExcludedResource)) {
        store
            .hide_library_source_files(source_id.to_string())
            .await
            .map_err(|_| DeviceError::Unavailable)?;
        return Err(DeviceError::ExcludedResource);
    }
    result
}

#[tauri::command]
pub(crate) async fn reopen_library_file(
    window: WebviewWindow,
    file_id: Uuid,
) -> Result<Selection, DeviceError> {
    let store = store(&window)?;
    let _modal = super::file_analysis::ReviewSlot::acquire()?;
    if window
        .state::<crate::analysis::run::Registry>()
        .is_running()
    {
        return Err(DeviceError::Busy);
    }
    let access = store
        .library_file_locator(file_id.to_string())
        .await
        .map_err(|_| DeviceError::Unavailable)?
        .ok_or(DeviceError::UnknownFile)?;
    let crate::persistence::library::FileAccess::Registered(tracked) = access else {
        return Err(DeviceError::SourceAccessRequired);
    };
    let device = window.state::<LibraryDevice>().0.clone();
    let result = tauri::async_runtime::spawn_blocking(move || device.reopen_library_file(tracked))
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    match result {
        Err(DeviceError::ExcludedResource) => {
            store
                .hide_library_file(file_id.to_string())
                .await
                .map_err(|_| DeviceError::Unavailable)?;
            Err(DeviceError::ExcludedResource)
        }
        Err(DeviceError::ScopeInactive | DeviceError::PermissionDenied) => {
            Err(DeviceError::SourceAccessRequired)
        }
        other => other,
    }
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
pub(crate) struct WorkspaceExclusions {
    scope_id: Uuid,
    generation: Uuid,
    change: Option<ExclusionChange>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExclusionChange {
    kind: ExclusionKind,
    id: Uuid,
    excluded: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum ExclusionKind {
    File,
    Folder,
    ProposalFile,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExclusionState {
    files: Vec<Uuid>,
    folders: Vec<Uuid>,
    proposal_files: Vec<Uuid>,
    excluded_files: Vec<Uuid>,
}

#[tauri::command]
pub(crate) async fn workspace_exclusions(
    window: WebviewWindow,
    request: WorkspaceExclusions,
) -> Result<ExclusionState, DeviceError> {
    let storage = store(&window)?;
    let device = window.state::<DeviceState>();
    let id = request.scope_id;
    let generation = request.generation;
    let workspace = device.catalog_workspace(&id.to_string())?;
    let directories = device.exclusion_directories(id, generation)?;
    if let Some(change) = request.change {
        let _lease = device.mutation_read_lease()?;
        let _slot = super::file_analysis::ReviewSlot::acquire()?;
        if window
            .state::<crate::analysis::run::Registry>()
            .is_running()
            || window.state::<super::organization::Registry>().is_running()
        {
            return Err(DeviceError::Busy);
        }
        let (kind, key) = match change.kind {
            ExclusionKind::Folder => (
                "folder",
                directories
                    .iter()
                    .find(|(id, _)| *id == change.id)
                    .map(|(_, key)| key.clone())
                    .ok_or(DeviceError::UnknownFile)?,
            ),
            ExclusionKind::File | ExclusionKind::ProposalFile => {
                let (_, mut resources) = device.scoped_selection(id, generation, &[change.id])?;
                let kind = match change.kind {
                    ExclusionKind::File => "file",
                    _ => "proposalFile",
                };
                (
                    kind,
                    resources.pop().ok_or(DeviceError::UnknownFile)?.object,
                )
            }
        };
        storage
            .set_exclusion(workspace.clone(), kind, key, change.excluded)
            .await
            .map_err(|_| DeviceError::Unavailable)?;
    }
    let saved = storage
        .exclusions(workspace)
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    if !saved.has_analysis_exclusions() && saved.proposal_files.is_empty() {
        return Ok(ExclusionState::default());
    }
    let files = device.listing_files(id, generation)?;
    let (_, resources) = device.scoped_selection(id, generation, &files)?;
    Ok(ExclusionState {
        files: resources
            .iter()
            .filter(|r| saved.files.contains(&r.object))
            .map(|r| r.file_id())
            .collect(),
        folders: directories
            .into_iter()
            .filter_map(|(id, key)| saved.folders.contains(&key).then_some(id))
            .collect(),
        proposal_files: resources
            .iter()
            .filter(|r| saved.proposal_files.contains(&r.object))
            .map(|r| r.file_id())
            .collect(),
        excluded_files: resources
            .iter()
            .filter(|r| saved.blocks_analysis(r))
            .map(|r| r.file_id())
            .collect(),
    })
}
