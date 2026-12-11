pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notch::init())
        .run(tauri::generate_context!())
        .expect("error while running notch example");
}
