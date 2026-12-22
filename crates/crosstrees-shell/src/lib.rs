//! crosstrees-shell — Tauri app: window, tray, IPC commands, event fan-out. Thin.
//! The only crate allowed to depend on Tauri (ADR 0002/0018).

/// Runs the Crosstrees desktop application.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Crosstrees shell");
}
