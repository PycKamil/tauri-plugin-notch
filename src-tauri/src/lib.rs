mod notch;
use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            app.manage(notch::NotchState::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            notch::show_notch_notification,
            notch::notch_latest,
            notch::notch_hide,
            notch::notch_action,
        ])
        .run(tauri::generate_context!())
        .expect("error while running notch example");
}
