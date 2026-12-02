use crate::{
    device::{DeviceError, DeviceState, search::Action},
    inference::{Failure, State, credentials, search},
    persistence::{Error, Store, search::Workspace},
};
use serde::Deserialize;
use tauri::{Manager, WebviewWindow, ipc::Response};
use uuid::Uuid;

fn authorized(window: &WebviewWindow) -> Result<(), Failure> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(Failure::new("accessDenied"))
    }
}

#[tauri::command]
pub(crate) async fn search_workspaces(window: WebviewWindow) -> Result<Vec<Workspace>, Failure> {
    authorized(&window)?;
    let store = window.state::<Result<Store, Error>>();
    store
        .as_ref()
        .as_ref()
        .map_err(|_| Failure::new("persistenceUnavailable"))?
        .search_workspaces()
        .await
        .map_err(|_| Failure::new("persistenceUnavailable"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Ask {
    session_id: Uuid,
    request_id: u32,
    workspace: Option<Uuid>,
    question: String,
    allowance: Option<i64>,
}

#[tauri::command]
pub(crate) async fn ask_movroot(
    window: WebviewWindow,
    request: Ask,
) -> Result<search::Reply, Failure> {
    authorized(&window)?;
    let state = window.state::<State>();
    let (lease, cancel) = state.begin_search(request.session_id, request.request_id)?;
    if request.allowance.is_some_and(|value| value < 0) {
        return Err(Failure::new("invalidRequest"));
    }
    let store = window.state::<Result<Store, Error>>();
    let device = window.state::<DeviceState>();
    let client = window.state::<reqwest::Client>();
    search::ask(
        store
            .as_ref()
            .as_ref()
            .map_err(|_| Failure::new("persistenceUnavailable"))?,
        &device,
        &state,
        lease,
        cancel,
        client.inner(),
        async {
            let key = super::inference::credential(credentials::resolve)
                .await?
                .into_key()
                .ok_or_else(|| Failure::new("credentialMissing"))?;
            if credentials::valid_key(&key) {
                Ok(key)
            } else {
                Err(Failure::new("invalidCredential"))
            }
        },
        request.workspace,
        request.question.trim(),
        request.allowance,
        false,
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FileAction {
    id: Uuid,
    version: Uuid,
    result: Uuid,
    action: Action,
}

#[tauri::command]
pub(crate) async fn search_file_action(
    window: WebviewWindow,
    request: FileAction,
) -> Result<Response, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    let store = window.state::<Result<Store, Error>>();
    let store = store
        .inner()
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?;
    let item = store
        .search_file(request.id, request.version, request.result)
        .await
        .map_err(|_| DeviceError::Unavailable)?
        .ok_or(DeviceError::ResourceChanged)?;
    perform_action(window.clone(), store, item, request.action).await
}

pub(crate) async fn perform_action(
    window: WebviewWindow,
    store: &Store,
    item: crate::persistence::search::Evidence,
    action: Action,
) -> Result<Response, DeviceError> {
    let _modal = super::file_analysis::ReviewSlot::acquire()?;
    let _workspace_read = window.state::<DeviceState>().mutation_read_lease()?;
    let path = store
        .registered_file_path(item.workspace.to_string(), item.object.clone())
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    let _read = crate::device::resources::READS
        .acquire()
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    tauri::async_runtime::spawn_blocking(move || {
        let device = window.state::<DeviceState>();
        let auxiliary = window.state::<super::library::LibraryDevice>();
        match path {
            Some(path) => device.registered_action(&item, std::path::Path::new(&path), action),
            None => device.search_action(&item, action).or_else(|error| {
                if error == DeviceError::ScopeInactive {
                    auxiliary.0.search_action(&item, action)
                } else {
                    Err(error)
                }
            }),
        }
        .map(Response::new)
    })
    .await
    .map_err(|_| DeviceError::Unavailable)?
}
