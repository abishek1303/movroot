mod analysis;
mod commands;
mod device;
mod inference;
mod persistence;

use tauri::{
    Manager, WebviewWindowBuilder,
    webview::PageLoadEvent,
    webview::{NewWindowResponse, Url},
};

fn allows_navigation(url: &Url, allowed_origin: &Url) -> bool {
    url.scheme() == allowed_origin.scheme()
        && url.host_str() == allowed_origin.host_str()
        && url.port_or_known_default() == allowed_origin.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none()
}

fn revoke_page(app: &tauri::AppHandle) {
    app.state::<inference::State>().page_loading();
    if let Some(plan) = app.state::<device::DeviceState>().page_loading() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Ok(store) = app
                .state::<Result<persistence::Store, persistence::Error>>()
                .inner()
            {
                let _ = store
                    .close_run(plan, persistence::runs::RunEnd::Interrupted)
                    .await;
            }
        });
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(device::DeviceState::default())
        .manage(commands::file_analysis::CacheGate(
            tokio::sync::Semaphore::new(2),
        ))
        .manage(inference::State::default())
        .invoke_handler(tauri::generate_handler![
            commands::device::select_device_scope,
            commands::history::read_workspace_history,
            commands::device::clear_device_scope,
            commands::device::discover_device_files,
            commands::device::read_device_listing_page,
            commands::device::cancel_device_operation,
            commands::device::read_device_file,
            commands::inference::muse_ember_key_status,
            commands::inference::set_muse_ember_key,
            commands::inference::remove_muse_ember_key,
            commands::inference::infer_muse_ember,
            commands::file_analysis::prepare_file_analysis,
            commands::file_analysis::approve_file_analysis,
            commands::file_analysis::discard_file_analysis,
            commands::file_analysis::infer_muse_ember_file,
            commands::file_analysis::load_file_analysis_cache,
            commands::file_analysis::publish_file_analysis,
            commands::file_analysis::file_analysis_usage,
            commands::file_analysis::file_analysis_cache_candidates,
            commands::inference::cancel_muse_ember_inference
        ])
        .setup(|app| {
            app.manage(inference::transport::client()?);
            app.manage(
                app.path()
                    .app_local_data_dir()
                    .ok()
                    .map_or(Err(persistence::Error::Location), |directory| {
                        persistence::Store::start(&directory.join("persistence"))
                    }),
            );
            let config = app.config();
            let window = &config.app.windows[0];
            let origin = if cfg!(dev) {
                config.build.dev_url.clone().expect("missing Vite URL")
            } else if cfg!(target_os = "windows") {
                Url::parse("http://tauri.localhost")?
            } else {
                Url::parse("tauri://localhost")?
            };
            let navigation_owner = app.handle().clone();
            WebviewWindowBuilder::from_config(app, window)?
                .on_navigation(move |url| {
                    let allowed = allows_navigation(url, &origin);
                    if allowed {
                        revoke_page(&navigation_owner);
                    }
                    allowed
                })
                .on_page_load(|window, payload| {
                    let state = window.state::<device::DeviceState>();
                    match payload.event() {
                        PageLoadEvent::Started => {
                            revoke_page(window.app_handle());
                        }
                        PageLoadEvent::Finished => {
                            state.page_ready();
                            window.state::<inference::State>().page_ready();
                        }
                    }
                })
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("could not run Movroot");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_requires_the_configured_origin() {
        for origin in [
            "tauri://localhost",
            "http://tauri.localhost",
            "http://127.0.0.1:5173",
        ] {
            let allowed = Url::parse(origin).unwrap();
            assert!(allows_navigation(
                &allowed.join("/index.html").unwrap(),
                &allowed
            ));
            for external in [
                "https://example.invalid",
                "file:///tmp/test.html",
                "http://127.0.0.1:5174",
                "http://tauri.localhost.example.invalid",
                "tauri://localhost:5173",
            ] {
                assert!(!allows_navigation(&Url::parse(external).unwrap(), &allowed));
            }
        }
    }
}
