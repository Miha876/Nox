use std::thread;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::engine::AppState;
use crate::icon_gen::{render_rgba, IconStyle};
use crate::models::{EngineStatus, StateSnapshot, StrategyId};

pub const TRAY_ID: &str = "nox-main-tray";

fn make_tray_icon(status: EngineStatus) -> Image<'static> {
    let style = match status {
        EngineStatus::Active | EngineStatus::Connecting => IconStyle::Active,
        EngineStatus::Idle | EngineStatus::Paused | EngineStatus::Error => IconStyle::Idle,
    };
    Image::new_owned(render_rgba(32, style), 32, 32)
}

fn make_tooltip(snap: &StateSnapshot) -> String {
    if snap.benchmark_running {
        return "Nox — Подбор стратегии ALT…".to_string();
    }
    match snap.status {
        EngineStatus::Active => format!(
            "Nox — Активен ({})",
            snap.settings.strategy_id.display_name()
        ),
        EngineStatus::Paused => "Nox — Пауза (активен VPN)".to_string(),
        EngineStatus::Connecting => "Nox — Подключение…".to_string(),
        EngineStatus::Error => "Nox — Ошибка запуска".to_string(),
        EngineStatus::Idle => "Nox — Остановлен".to_string(),
    }
}

fn build_tray_menu(app: &AppHandle, snap: &StateSnapshot) -> tauri::Result<Menu<tauri::Wry>> {
    let visible = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);

    let controls_enabled = !snap.benchmark_running;

    let status_text = if snap.benchmark_running {
        "Nox · Подбор стратегии…".to_string()
    } else {
        match snap.status {
            EngineStatus::Active => format!(
                "Nox · Активен ({})",
                snap.settings.strategy_id.display_name()
            ),
            EngineStatus::Paused => "Nox · Пауза (активен VPN)".to_string(),
            EngineStatus::Connecting => "Nox · Подключение…".to_string(),
            EngineStatus::Error => "Nox · Ошибка".to_string(),
            EngineStatus::Idle => "Nox · Остановлен".to_string(),
        }
    };

    let header = MenuItem::with_id(app, "tray_status", status_text, false, None::<&str>)?;
    let sep_top = PredefinedMenuItem::separator(app)?;

    let toggle_win_label = if visible {
        "Свернуть в трей"
    } else {
        "Открыть Nox"
    };
    let toggle_win = MenuItem::with_id(
        app,
        "tray_toggle_window",
        toggle_win_label,
        true,
        None::<&str>,
    )?;

    let power_label = if snap.benchmark_running {
        "Идёт подбор ALT…"
    } else {
        match snap.status {
            EngineStatus::Active | EngineStatus::Connecting | EngineStatus::Paused => {
                "Остановить обход"
            }
            EngineStatus::Idle | EngineStatus::Error => "Включить обход",
        }
    };
    let toggle_power = MenuItem::with_id(
        app,
        "tray_toggle_power",
        power_label,
        controls_enabled,
        None::<&str>,
    )?;

    let mut strat_items = Vec::with_capacity(StrategyId::ALL.len());
    for strat in StrategyId::ALL {
        let id = format!("tray_strat_{}", strat.id_str());
        let checked = snap.settings.strategy_id == strat;
        let item = CheckMenuItem::with_id(
            app,
            id,
            strat.display_name(),
            controls_enabled,
            checked,
            None::<&str>,
        )?;
        strat_items.push(item);
    }
    let strat_refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = strat_items
        .iter()
        .map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>)
        .collect();
    let strat_submenu = Submenu::with_id_and_items(
        app,
        "tray_strategies",
        format!("Стратегия: {}", snap.settings.strategy_id.display_name()),
        controls_enabled,
        &strat_refs,
    )?;

    let sep_mid = PredefinedMenuItem::separator(app)?;
    let open_logs = MenuItem::with_id(app, "tray_open_logs", "Открыть журнал", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray_quit", "Выход", true, None::<&str>)?;

    Menu::with_items(
        app,
        &[
            &header,
            &sep_top,
            &toggle_win,
            &toggle_power,
            &strat_submenu,
            &sep_mid,
            &open_logs,
            &quit,
        ],
    )
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        let _ = app.emit("nox://window-shown", ());
    }
    let state = app.state::<AppState>();
    let snap = state.snapshot();
    refresh_tray(app, &snap);
}

pub fn hide_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    let state = app.state::<AppState>();
    let snap = state.snapshot();
    refresh_tray(app, &snap);
}

pub fn setup_tray(app: &AppHandle, initial: &StateSnapshot) -> tauri::Result<()> {
    let menu = build_tray_menu(app, initial)?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(make_tray_icon(initial.status))
        .tooltip(make_tooltip(initial))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray_icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray_icon.app_handle();
                let visible = app
                    .get_webview_window("main")
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false);
                if visible {
                    hide_main_window(app);
                } else {
                    show_main_window(app);
                }
            }
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();
            handle_tray_menu(app, &id);
        })
        .build(app)?;

    Ok(())
}

pub fn refresh_tray(app: &AppHandle, snap: &StateSnapshot) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(make_tray_icon(snap.status)));
        let _ = tray.set_tooltip(Some(make_tooltip(snap)));
        if let Ok(menu) = build_tray_menu(app, snap) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

fn handle_tray_menu(app: &AppHandle, id: &str) {
    match id {
        "tray_toggle_window" => {
            let visible = app
                .get_webview_window("main")
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false);
            if visible {
                hide_main_window(app);
            } else {
                show_main_window(app);
            }
        }
        "tray_toggle_power" => {
            let app_clone = app.clone();
            let state = app.state::<AppState>().inner().clone();
            if state.is_benchmark_running() {
                return;
            }
            thread::spawn(move || {
                let snap = state.snapshot();
                if snap.benchmark_running {
                    return;
                }
                match snap.status {
                    EngineStatus::Active | EngineStatus::Connecting | EngineStatus::Paused => {
                        let _ = state.stop_engine(&app_clone);
                    }
                    EngineStatus::Idle | EngineStatus::Error => {
                        let _ = state.start_engine(&app_clone);
                    }
                }
            });
        }
        "tray_open_logs" => {
            show_main_window(app);
            let _ = app.emit("nox://navigate", "logs");
        }
        "tray_quit" => {
            let state = app.state::<AppState>().inner().clone();
            if let Err(err) = state.shutdown_sync() {
                state.push_log(app, "core", "err", "трей", err);
            }
            app.exit(0);
        }
        other => {
            if let Some(strat_id) = other
                .strip_prefix("tray_strat_")
                .and_then(StrategyId::from_id_str)
            {
                let app_clone = app.clone();
                let state = app.state::<AppState>().inner().clone();
                if state.is_benchmark_running() {
                    return;
                }
                thread::spawn(move || {
                    let _ = state.select_strategy(&app_clone, strat_id);
                });
            }
        }
    }
}
