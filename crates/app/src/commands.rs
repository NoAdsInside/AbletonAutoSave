//! Commands called from the settings window, and shared actions used by the tray menu.

use aas_core::config::Settings;
use aas_core::engine::Status;
use aas_core::session::{self, SessionInfo};
use aas_core::{live, prefs, restore};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::AppState;

#[derive(Serialize)]
pub struct AppInfo {
    version: String,
    sessions_root: String,
    log_file: String,
    settings_file: String,
    live_prefs: Option<String>,
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> Status {
    state.status.lock().unwrap().clone()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let settings = settings.sanitized();
    settings
        .save(&state.paths.settings_file)
        .map_err(|e| format!("Could not save settings: {e}"))?;
    let previous = std::mem::replace(&mut *state.settings.lock().unwrap(), settings.clone());
    if previous.start_at_login != settings.start_at_login {
        crate::apply_autostart(&app, settings.start_at_login);
    }
    if let Some(engine) = state.engine.lock().unwrap().as_ref() {
        engine.update_settings(settings.clone());
    }
    Ok(settings)
}

#[tauri::command]
pub fn list_sessions(state: State<'_, AppState>) -> Vec<SessionInfo> {
    session::list_sessions(&state.paths.sessions_root)
        .into_iter()
        .map(|s| s.info)
        .collect()
}

#[tauri::command]
pub fn restore_latest(app: AppHandle) -> String {
    restore_latest_message(&app)
}

#[tauri::command]
pub fn open_sessions_folder(app: AppHandle) -> Result<(), String> {
    open_folder(&app)
}

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        sessions_root: state.paths.sessions_root.display().to_string(),
        log_file: state.paths.log_file.display().to_string(),
        settings_file: state.paths.settings_file.display().to_string(),
        live_prefs: prefs::newest_live12().map(|p| p.display().to_string()),
    }
}

/// Restore the newest unsaved session and describe the result for the user.
pub fn restore_latest_message(app: &AppHandle) -> String {
    let state = app.state::<AppState>();
    let Some(prefs_dir) = prefs::newest_live12() else {
        return "No Live 12 preferences folder was found.".into();
    };
    match restore::restore_latest(&state.paths.sessions_root, &prefs_dir, live::live_running()) {
        Ok(outcome) => outcome.describe(),
        Err(e) => format!("Restore failed: {e}"),
    }
}

pub fn open_folder(app: &AppHandle) -> Result<(), String> {
    let path = app.state::<AppState>().paths.sessions_root.clone();
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| format!("Could not open the sessions folder: {e}"))
}
