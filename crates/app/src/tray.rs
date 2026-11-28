//! Tray (Windows) / menu-bar (macOS) icon and menu.

use aas_core::engine::Status;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

use crate::{commands, AppState};

const TRAY_ID: &str = "main";

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", Status::Idle.summary(), false, None::<&str>)?;
    let restore = MenuItem::with_id(
        app,
        "restore",
        "Restore last unsaved session",
        true,
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open", "Open sessions folder", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Ableton Auto-Save", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &restore,
            &open,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    // macOS: monochrome template image that adapts to light/dark menu bars.
    // Windows: the colour icon (a template image would be invisible on a dark taskbar).
    let (icon, template) = if cfg!(target_os = "macos") {
        (
            Image::from_bytes(include_bytes!("../icons/tray-template.png"))?,
            true,
        )
    } else {
        (
            Image::from_bytes(include_bytes!("../icons/32x32.png"))?,
            false,
        )
    };

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .icon_as_template(template)
        .tooltip(format!("Ableton Auto-Save: {}", Status::Idle.summary()))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "restore" => {
                let message = commands::restore_latest_message(app);
                let _ = tauri_plugin_notification::NotificationExt::notification(app)
                    .builder()
                    .title("Restore last unsaved session")
                    .body(message)
                    .show();
            }
            "open" => {
                let _ = commands::open_folder(app);
            }
            "settings" => show_settings(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;

    *app.state::<AppState>().status_item.lock().unwrap() = Some(status);
    Ok(())
}

pub fn update_status(app: &AppHandle, status: &Status) {
    let summary = status.summary();
    if let Some(item) = app.state::<AppState>().status_item.lock().unwrap().as_ref() {
        let _ = item.set_text(&summary);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("Ableton Auto-Save: {summary}")));
    }
}

pub fn show_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
