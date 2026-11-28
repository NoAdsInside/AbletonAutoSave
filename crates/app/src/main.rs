//! Ableton Auto-Save: tray / menu-bar companion app.
//!
//! Starts the protection engine (aas-core) in the background, shows its status in the
//! tray, and offers a settings window. The app keeps running when the window is closed;
//! "Quit" in the tray menu stops it.

// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod tray;

use std::path::PathBuf;
use std::sync::Mutex;

use aas_core::config::Settings;
use aas_core::engine::{self, EngineConfig, EngineEvent, EngineHandle, Status};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_notification::NotificationExt;

pub struct Paths {
    pub data_dir: PathBuf,
    pub sessions_root: PathBuf,
    pub settings_file: PathBuf,
    pub log_file: PathBuf,
}

pub struct AppState {
    pub paths: Paths,
    pub settings: Mutex<Settings>,
    pub status: Mutex<Status>,
    pub engine: Mutex<Option<EngineHandle>>,
    pub status_item: Mutex<Option<tauri::menu::MenuItem<Wry>>>,
}

fn main() {
    tauri::Builder::default()
        // Must be first: a second launch focuses the running instance instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_settings(app)
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::save_settings,
            commands::list_sessions,
            commands::restore_latest,
            commands::open_sessions_folder,
            commands::app_info,
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let data_dir = app.path().app_local_data_dir()?;
            let paths = Paths {
                sessions_root: data_dir.join("sessions"),
                settings_file: data_dir.join("settings.json"),
                log_file: data_dir.join("companion.log"),
                data_dir,
            };
            std::fs::create_dir_all(&paths.sessions_root)?;
            let settings = Settings::load(&paths.settings_file);
            // Write the file on first run so users can find and inspect it.
            if !paths.settings_file.exists() {
                let _ = settings.save(&paths.settings_file);
            }
            apply_autostart(app.handle(), settings.start_at_login);

            app.manage(AppState {
                settings: Mutex::new(settings.clone()),
                status: Mutex::new(Status::Idle),
                engine: Mutex::new(None),
                status_item: Mutex::new(None),
                paths,
            });
            tray::create(app.handle())?;

            let state = app.state::<AppState>();
            let config = EngineConfig::new(
                state.paths.sessions_root.clone(),
                Some(state.paths.log_file.clone()),
                settings,
            );
            let handle = app.handle().clone();
            let engine = engine::spawn(config, move |event| on_engine_event(&handle, event));
            *state.engine.lock().unwrap() = Some(engine);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the settings window hides it; the app keeps protecting in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building the app")
        .run(|app, event| match event {
            // Keep running with no windows open; only an explicit Quit (exit code set) exits.
            RunEvent::ExitRequested {
                api, code: None, ..
            } => api.prevent_exit(),
            RunEvent::Exit => {
                if let Some(engine) = app.state::<AppState>().engine.lock().unwrap().take() {
                    engine.shutdown();
                }
            }
            _ => {}
        });
}

pub fn apply_autostart(app: &AppHandle, enabled: bool) {
    let autolaunch = app.autolaunch();
    let result = if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    };
    if let Err(e) = result {
        eprintln!("could not update start-at-login: {e}");
    }
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    let enabled = app
        .state::<AppState>()
        .settings
        .lock()
        .unwrap()
        .notifications;
    if enabled {
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

fn on_engine_event(app: &AppHandle, event: EngineEvent) {
    match event {
        EngineEvent::Status(status) => {
            *app.state::<AppState>().status.lock().unwrap() = status.clone();
            tray::update_status(app, &status);
            let _ = app.emit("status", &status);
        }
        EngineEvent::SnapshotTaken { .. } | EngineEvent::SaveDetected { .. } => {
            let _ = app.emit("sessions-changed", ());
        }
        EngineEvent::UnsavedExit {
            restored, detail, ..
        } => {
            let title = if restored {
                "Unsaved work protected"
            } else {
                "Unsaved work kept"
            };
            notify(app, title, &detail);
            let _ = app.emit("sessions-changed", ());
        }
        EngineEvent::LiveCrashed { .. } => {
            notify(
                app,
                "Live quit unexpectedly",
                "Live will offer its own crash recovery when it opens. A copy is also kept for the retention period.",
            );
            let _ = app.emit("sessions-changed", ());
        }
    }
}
