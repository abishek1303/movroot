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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HistoryRequest {
    query: HistoryQuery,
    before: Option<i64>,
    page_size: Option<usize>,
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
    if request.before.is_some_and(|value| value <= 0)
        || request.search.len() > 512
        || request.page_size.is_some_and(|size| {
            !matches!(request.query, HistoryQuery::OrganizationSessions)
                || !matches!(size, 10 | 25 | 50)
        })
    {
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
            request.page_size,
        )
        .await
        .map_err(|error| match error {
            persistence::Error::Busy => DeviceError::Busy,
            _ => DeviceError::Unavailable,
        })
}
