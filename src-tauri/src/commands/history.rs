use crate::{
    device::DeviceError,
    persistence::{
        self,
        history::{HistoryPage, HistoryQuery},
    },
};
use serde::Deserialize;
use tauri::{Manager, WebviewWindow};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryRequest {
    query: HistoryQuery,
    before: Option<i64>,
    #[serde(default)]
    search: String,
}

#[tauri::command]
pub(crate) async fn read_workspace_history(
    window: WebviewWindow,
    request: HistoryRequest,
) -> Result<HistoryPage, DeviceError> {
    if window.label() != "main" {
        return Err(DeviceError::PermissionDenied);
    }
    if request.before.is_some_and(|value| value <= 0) || request.search.len() > 512 {
        return Err(DeviceError::InvalidRequest);
    }
    window
        .state::<Result<persistence::Store, persistence::Error>>()
        .as_ref()
        .map_err(|_| DeviceError::Unavailable)?
        .search_history(
            request.query,
            request.before,
            request.search.trim().to_owned(),
        )
        .await
        .map_err(|error| match error {
            persistence::Error::Busy => DeviceError::Busy,
            _ => DeviceError::Unavailable,
        })
}
