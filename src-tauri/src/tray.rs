//! Menu bar / system tray icon, running in the background with the window closed, and system
//! notifications for events that happen while the window isn't in front of the user.

use crate::events::Event;
use crate::AppState;
use std::sync::Arc;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_notification::NotificationExt;

/// Menu items whose checked state mirrors the config.
pub struct TrayItems {
    pub autopilot: CheckMenuItem<Wry>,
    pub background: CheckMenuItem<Wry>,
}

pub fn show_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Hide the window but keep the app (and its autopilot / watchers) running.
pub fn hide_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    // Without a window there is nothing to show in the Dock; live in the menu bar only.
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

pub fn build(app: &AppHandle, st: &Arc<AppState>) -> tauri::Result<TrayItems> {
    let cfg = st.cfg();
    let open = MenuItem::with_id(app, "open", "Open Cognix", true, None::<&str>)?;
    let autopilot = CheckMenuItem::with_id(app, "autopilot", "Git Autopilot", true, cfg.git_autopilot, None::<&str>)?;
    let background = CheckMenuItem::with_id(app, "background", "Keep running when closed", true, cfg.background, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Cognix", true, Some("CmdOrCtrl+Q"))?;
    let sep = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&open, &sep()?, &autopilot, &background, &sep()?, &quit])?;

    let st2 = st.clone();
    TrayIconBuilder::with_id("cognix")
        .icon_templated(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Cognix")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, e| match e.id.as_ref() {
            "open" => show_window(app),
            "quit" => app.exit(0),
            "autopilot" | "background" => {
                let mut cfg = st2.cfg();
                if e.id.as_ref() == "autopilot" {
                    cfg.git_autopilot = !cfg.git_autopilot;
                } else {
                    cfg.background = !cfg.background;
                }
                let _ = cfg.save();
                *st2.config.write().unwrap() = cfg.clone();
                sync_items(app, &cfg);
                // Let the UI pick up the change.
                (st2.emitter())(Event::ConfigChanged { config: serde_json::to_value(&cfg).unwrap_or_default() });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(TrayItems { autopilot, background })
}

/// Keep the tray's check marks in line with the config (e.g. after toggling Autopilot in the UI).
pub fn sync_items(app: &AppHandle, cfg: &crate::config::Config) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items.autopilot.set_checked(cfg.git_autopilot);
        let _ = items.background.set_checked(cfg.background);
    }
}

fn window_in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false)).unwrap_or(false)
}

/// Turn background-worthy events into system notifications when the user isn't looking at the app.
pub fn notify(app: &AppHandle, e: &Event) {
    let (title, body) = match e {
        Event::TurnEnd { ok, error, .. } => {
            if error.as_deref() == Some("cancelled") {
                return;
            }
            if *ok { ("Task finished".to_string(), "Cognix finished working on your request.".to_string()) } else { ("Task failed".to_string(), error.clone().unwrap_or_default()) }
        }
        Event::GitWatch { project, kind, detail, .. } => match kind.as_str() {
            "pulled" | "pending" | "error" => (project.clone(), detail.clone()),
            _ => return,
        },
        Event::GitLog { flow, step, status, detail, .. } if step == "flow" => match status.as_str() {
            "done" => (flow.clone(), "Flow completed".to_string()),
            "err" => (flow.clone(), if detail.is_empty() { "Flow failed".to_string() } else { detail.clone() }),
            _ => return,
        },
        Event::Approval { tool, .. } => ("Cognix needs your approval".to_string(), format!("An agent wants to run {tool}.")),
        _ => return,
    };
    if window_in_front(app) {
        return;
    }
    let _ = app.notification().builder().title(title).body(body).show();
}
