fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "select_device_scope",
            "read_workspace_history",
            "clear_device_scope",
            "discover_device_files",
            "read_device_listing_page",
            "cancel_device_operation",
            "read_device_file",
            "muse_ember_key_status",
            "set_muse_ember_key",
            "remove_muse_ember_key",
            "infer_muse_ember",
            "prepare_file_analysis",
            "approve_file_analysis",
            "discard_file_analysis",
            "infer_muse_ember_file",
            "load_file_analysis_cache",
            "publish_file_analysis",
            "file_analysis_usage",
            "file_analysis_cache_candidates",
            "cancel_muse_ember_inference",
        ]),
    ))
    .expect("could not build Movroot permissions");
}
