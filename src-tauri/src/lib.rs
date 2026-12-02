mod analysis;
mod commands;
mod device;
mod execution;
mod inference;
mod organization;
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
    app.state::<analysis::run::Registry>().revoke(None);
    app.state::<inference::State>().page_loading();
    app.state::<device::DeviceState>().page_loading();
    app.state::<commands::library::LibraryDevice>()
        .0
        .page_loading();
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(device::DeviceState::default())
        .manage(device::watch::LibraryWatch::default())
        .manage(commands::library::LibraryDevice::default())
        .manage(commands::execution::Registry::default())
        .manage(analysis::run::Registry::default())
        .manage(commands::file_analysis::CacheGate::default())
        .manage(inference::State::default())
        .manage(commands::organization::Registry::default())
        .invoke_handler(tauri::generate_handler![
            commands::device::select_device_scope,
            commands::library::library_changes,
            commands::library::refresh_library_watch,
            commands::library::list_library_files,
            commands::library::record_library_sync,
            commands::library::workspace_exclusions,
            commands::library::library_file_details,
            commands::library::library_file_action,
            commands::library::list_library_sources,
            commands::library::register_library_scope,
            commands::library::reopen_library_source,
            commands::library::reopen_library_file,
            commands::library::remove_library_source,
            commands::library::release_spending_limit,
            commands::search::search_workspaces,
            commands::search::ask_movroot,
            commands::search::search_file_action,
            commands::execution::start_organization_execution,
            commands::execution::organization_execution_updates,
            commands::execution::cancel_organization_execution,
            commands::execution::reconcile_organization_execution,
            commands::organization::start_organization_run,
            commands::organization::organization_run_updates,
            commands::organization::validate_organization_results,
            commands::organization::cancel_organization_run,
            commands::organization::read_organization_workspace,
            commands::organization::edit_organization_plan,
            commands::organization::repair_organization_plan,
            commands::organization::accept_organization_moves,
            commands::organization::add_organization_folder,
            commands::organization::bind_organization_current_folder,
            commands::analysis_run::file_analysis_session,
            commands::analysis_run::start_file_analysis_run,
            commands::analysis_run::file_analysis_run_updates,
            commands::analysis_run::validate_file_analysis_results,
            commands::analysis_run::cancel_file_analysis_run,
            commands::analysis_run::get_file_analysis_result,
            commands::analysis_run::preview_file_analysis_continuation,
            commands::history::read_workspace_history,
            commands::device::clear_device_scope,
            commands::device::discover_device_files,
            commands::device::read_device_listing_page,
            commands::device::cancel_device_operation,
            commands::device::read_device_file,
            commands::inference::muse_ember_key_status,
            commands::inference::open_meta_key_dashboard,
            commands::inference::validate_muse_ember_key,
            commands::inference::set_muse_ember_key,
            commands::inference::remove_muse_ember_key,
            commands::inference::infer_muse_ember,
            commands::file_analysis::load_file_analysis_cache,
            commands::file_analysis::validate_recovered_file_analysis,
            commands::file_analysis::file_analysis_usage,
            commands::file_analysis::file_analysis_cache_candidates,
            commands::inference::cancel_muse_ember_inference
        ])
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
                )
            {
                revoke_page(window.app_handle());
            }
        })
        .setup(|app| {
            app.manage(inference::transport::client()?);
            let directory = if inference::benchmark_enabled() {
                std::env::var_os("MOVROOT_BENCHMARK_DIR")
                    .map(std::path::PathBuf::from)
                    .filter(|path| path.is_absolute() && path.is_dir())
            } else {
                app.path().app_local_data_dir().ok()
            };
            app.manage(
                directory.map_or(Err(persistence::Error::Location), |directory| {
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
                            window
                                .state::<commands::library::LibraryDevice>()
                                .0
                                .page_ready();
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
