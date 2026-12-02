use crate::inference::{
    Failure, State,
    credentials::{self, Action},
    transport,
};
use serde::{Deserialize, Serialize};
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

fn authorize(window: &WebviewWindow) -> Result<(), Failure> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(Failure::new("accessDenied"))
    }
}

pub(super) async fn credential<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| Failure::new("credentialStore"))?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    session_id: Uuid,
    source: credentials::Source,
    remaining_dispatches: u8,
}

#[tauri::command]
pub async fn muse_ember_key_status(window: WebviewWindow) -> Result<Status, Failure> {
    authorize(&window)?;
    let binding = window.state::<State>();
    let lease = binding.credential(None)?;
    let source = credential(credentials::resolve).await?.source();
    Ok(Status {
        session_id: lease.session_id(),
        source,
        remaining_dispatches: lease.remaining()?,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeyRequest {
    session_id: Uuid,
    key: String,
}

#[tauri::command]
pub async fn set_muse_ember_key(window: WebviewWindow, request: KeyRequest) -> Result<(), Failure> {
    authorize(&window)?;
    if !credentials::valid_key(&request.key) {
        return Err(Failure::new("invalidCredential"));
    }
    let binding = window.state::<State>();
    let lease = binding.credential(Some(request.session_id))?;
    transport::validate_key(window.state::<reqwest::Client>().inner(), &request.key).await?;
    lease.remaining()?;
    credential(move || credentials::access(Action::Save(request.key))).await?;
    lease.remaining().map(|_| ())
}

#[tauri::command]
pub async fn remove_muse_ember_key(window: WebviewWindow, session_id: Uuid) -> Result<(), Failure> {
    authorize(&window)?;
    let binding = window.state::<State>();
    let lease = binding.credential(Some(session_id))?;
    credential(|| credentials::access(Action::Remove)).await?;
    lease.remaining().map(|_| ())
}

#[tauri::command]
pub async fn validate_muse_ember_key(
    window: WebviewWindow,
    session_id: Uuid,
) -> Result<(), Failure> {
    authorize(&window)?;
    let binding = window.state::<State>();
    let _lease = binding.credential(Some(session_id))?;
    let key = credential(credentials::resolve)
        .await?
        .into_key()
        .ok_or_else(|| Failure::new("credentialMissing"))?;
    transport::validate_key(window.state::<reqwest::Client>().inner(), &key).await
}

#[tauri::command]
pub async fn open_meta_key_dashboard(window: WebviewWindow) -> Result<(), Failure> {
    authorize(&window)?;
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(target_os = "macos")]
        let status = std::process::Command::new("/usr/bin/open")
            .arg("https://dev.meta.ai/")
            .status();
        #[cfg(windows)]
        let status = {
            use windows_sys::Win32::UI::{
                Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
            };
            let open = "open\0".encode_utf16().collect::<Vec<u16>>();
            let url = "https://dev.meta.ai/\0"
                .encode_utf16()
                .collect::<Vec<u16>>();
            // The wide strings are nul terminated and live for the duration of the shell call.
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    open.as_ptr(),
                    url.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if result as isize > 32 {
                Ok(())
            } else {
                Err(std::io::Error::other("Could not open dashboard"))
            }
        };
        #[cfg(not(any(target_os = "macos", windows)))]
        let status: std::io::Result<()> = Err(std::io::ErrorKind::Unsupported.into());
        #[cfg(target_os = "macos")]
        let status = status.and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(std::io::ErrorKind::Other.into())
            }
        });
        status.map_err(|_| Failure::new("transportError"))
    })
    .await
    .map_err(|_| Failure::new("transportError"))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InferenceRequest {
    session_id: Uuid,
    request_id: u32,
    body: String,
}

#[cfg(not(dev))]
#[tauri::command]
pub async fn infer_muse_ember(
    window: WebviewWindow,
    request: InferenceRequest,
) -> Result<transport::Reply, Failure> {
    let _ = (window, request.session_id, request.request_id, request.body);
    Err(Failure::new("accessDenied"))
}

#[cfg(dev)]
#[tauri::command]
pub async fn infer_muse_ember(
    window: WebviewWindow,
    request: InferenceRequest,
) -> Result<transport::Reply, Failure> {
    authorize(&window)?;
    let binding = window.state::<State>();
    let (lease, mut cancel) = binding.begin(request.session_id, request.request_id)?;
    let body = transport::validate(&request.body)?;
    let key = credential(credentials::resolve)
        .await?
        .into_key()
        .ok_or_else(|| Failure::new("credentialMissing"))?;
    if !credentials::valid_key(&key) {
        return Err(Failure::new("invalidCredential"));
    }
    let client = window.state::<reqwest::Client>();
    let mut dispatched = false;
    let result = tokio::select! {
        biased;
        reply = async {
            lease.wait_for_pacing().await;
            lease.dispatch()?;
            dispatched = true;
            transport::send(&client, &key, body).await
        } => reply,
        _ = &mut cancel => Err(Failure::new("cancelled")),
    };
    if dispatched {
        match &result {
            Ok(reply) => {
                binding.finish_file_send(
                    Some(reply.http_status),
                    None,
                    reply.cooldown,
                    reply.quota,
                    std::time::Duration::ZERO,
                );
            }
            Err(failure) => {
                binding.finish_file_send(
                    failure.http_status,
                    Some(failure.code),
                    failure.retry_after_seconds,
                    Default::default(),
                    std::time::Duration::ZERO,
                );
            }
        }
    }
    result
}

#[tauri::command]
pub fn cancel_muse_ember_inference(
    window: WebviewWindow,
    session_id: Uuid,
    request_id: u32,
) -> Result<(), Failure> {
    authorize(&window)?;
    window.state::<State>().cancel(session_id, request_id);
    Ok(())
}
