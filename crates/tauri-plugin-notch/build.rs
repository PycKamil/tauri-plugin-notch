const COMMANDS: &[&str] = &[
    "show_notch_notification",
    "notch_latest",
    "notch_hide",
    "notch_action",
    "update_notch_activity",
    "expand_notch",
    "collapse_notch",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).build();
}
