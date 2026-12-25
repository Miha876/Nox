#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod benchmark;
mod config;
mod engine;
mod icon_gen;
mod integrity;
mod models;
mod strategies;
mod tray;
mod updater;
mod vpn;

use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

use crate::engine::AppState;
use crate::models::{
    BenchmarkReport, DriverMode, IntegrityReport, LogEntry, StateSnapshot, StrategyId,
    StrategyInfo, ThemeMode, UpdateInfo, WindowDisplayState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SettingFlag {
    AutoConnect,
    MinimizeToTray,
    StartMinimized,
    GameFilter,
    UseYoutubeHostlist,
    AutoPauseOnVpn,
}

impl SettingFlag {
    fn as_str(self) -> &'static str {
        match self {
            SettingFlag::AutoConnect => "auto_connect",
            SettingFlag::MinimizeToTray => "minimize_to_tray",
            SettingFlag::StartMinimized => "start_minimized",
            SettingFlag::GameFilter => "game_filter",
            SettingFlag::UseYoutubeHostlist => "use_youtube_hostlist",
            SettingFlag::AutoPauseOnVpn => "auto_pause_on_vpn",
        }
    }
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> StateSnapshot {
    state.snapshot()
}

#[tauri::command]
fn get_strategies() -> Vec<StrategyInfo> {
    strategies::all_strategies()
}

#[tauri::command]
fn get_logs(state: State<'_, AppState>) -> Vec<LogEntry> {
    state.logs()
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) {
    state.clear_logs();
}

#[tauri::command]
async fn start_engine(app: AppHandle, state: State<'_, AppState>) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.start_engine(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка задачи запуска: {e}"))?
}

#[tauri::command]
async fn stop_engine(app: AppHandle, state: State<'_, AppState>) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.stop_engine(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка задачи остановки: {e}"))?
}

#[tauri::command]
async fn select_strategy(
    app: AppHandle,
    state: State<'_, AppState>,
    strategy_id: StrategyId,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.select_strategy(&app, strategy_id))
        .await
        .map_err(|e| format!("Внутренняя ошибка смены стратегии: {e}"))?
}

#[tauri::command]
async fn set_driver_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    driver_mode: DriverMode,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.set_driver_mode(&app, driver_mode))
        .await
        .map_err(|e| format!("Внутренняя ошибка смены режима WinDivert: {e}"))?
}

#[tauri::command]
async fn update_setting(
    app: AppHandle,
    state: State<'_, AppState>,
    key: SettingFlag,
    value: bool,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.update_flag(&app, key.as_str(), value))
        .await
        .map_err(|e| format!("Внутренняя ошибка обновления настроек: {e}"))?
}

#[tauri::command]
async fn set_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    theme: ThemeMode,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.set_theme(&app, theme))
        .await
        .map_err(|e| format!("Внутренняя ошибка смены темы: {e}"))?
}

#[tauri::command]
async fn set_accent_color(
    app: AppHandle,
    state: State<'_, AppState>,
    accent_color: String,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.set_accent_color(&app, accent_color))
        .await
        .map_err(|e| format!("Внутренняя ошибка смены цвета акцента: {e}"))?
}

#[tauri::command]
async fn set_autostart(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    consent_confirmed: bool,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.set_autostart(&app, enabled, consent_confirmed))
        .await
        .map_err(|e| format!("Внутренняя ошибка настройки автозагрузки: {e}"))?
}

#[tauri::command]
async fn reset_settings(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.reset_settings(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка сброса настроек: {e}"))?
}

#[tauri::command]
async fn verify_integrity(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<IntegrityReport, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.verify_integrity(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка проверки целостности: {e}"))
}

#[tauri::command]
async fn start_alt_benchmark(
    app: AppHandle,
    state: State<'_, AppState>,
    is_first_run: Option<bool>,
) -> Result<(), String> {
    let st = state.inner().clone();
    let first_run = is_first_run.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || st.start_alt_benchmark(&app, first_run))
        .await
        .map_err(|e| format!("Внутренняя ошибка запуска теста ALT: {e}"))?
}

#[tauri::command]
fn cancel_alt_benchmark(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.cancel_alt_benchmark(&app)
}

#[tauri::command]
async fn mark_intro_shown(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.mark_intro_shown(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка фиксации показа заставки: {e}"))?
}

#[tauri::command]
async fn skip_first_launch_onboarding(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.skip_first_launch_onboarding(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка пропуска приветствия: {e}"))?
}

#[tauri::command]
fn get_window_display_state(app: AppHandle) -> WindowDisplayState {
    if let Some(win) = app.get_webview_window("main") {
        WindowDisplayState {
            visible: win.is_visible().unwrap_or(false),
            minimized: win.is_minimized().unwrap_or(false),
            focused: win.is_focused().unwrap_or(false),
        }
    } else {
        WindowDisplayState {
            visible: false,
            minimized: false,
            focused: false,
        }
    }
}

#[tauri::command]
fn get_last_benchmark_report(state: State<'_, AppState>) -> Option<BenchmarkReport> {
    state.last_benchmark_report()
}

#[tauri::command]
fn get_available_update(state: State<'_, AppState>) -> Option<UpdateInfo> {
    state.available_update()
}

#[tauri::command]
fn open_release_page(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    updater::open_releases_page_external()?;
    state.push_log(
        &app,
        "sys",
        "sys",
        "релиз",
        format!(
            "Открыта официальная страница релиза: {}",
            updater::GITHUB_LATEST_RELEASE_PAGE
        ),
    );
    Ok(())
}

#[tauri::command]
async fn install_available_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let st = state.inner().clone();
    let app_for_task = app.clone();
    tauri::async_runtime::spawn_blocking(move || st.install_available_update(&app_for_task))
        .await
        .map_err(|e| format!("Внутренняя ошибка обновления: {e}"))??;

    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        app.exit(0);
    });
    Ok(())
}

#[tauri::command]
fn hide_to_tray(app: AppHandle, state: State<'_, AppState>) {
    tray::hide_main_window(&app);
    state.push_log(
        &app,
        "sys",
        "sys",
        "трей",
        "Окно свёрнуто в область уведомлений",
    );
}

#[tauri::command]
fn quit_app(app: AppHandle, state: State<'_, AppState>) {
    if let Err(err) = state.shutdown_sync() {
        state.push_log(&app, "core", "err", "выход", err);
    }
    app.exit(0);
}

fn launched_minimized_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| {
        let a = arg.as_ref();
        a.eq_ignore_ascii_case("--minimized") || a.eq_ignore_ascii_case("/minimized")
    })
}

fn launched_postinstall_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| {
        let a = arg.as_ref();
        a.eq_ignore_ascii_case("--postinstall") || a.eq_ignore_ascii_case("/postinstall")
    })
}

fn should_hide_on_boot(
    start_minimized_arg: bool,
    postinstall_arg: bool,
    start_minimized_setting: bool,
) -> bool {
    !postinstall_arg && (start_minimized_arg || start_minimized_setting)
}

fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    let start_minimized_arg = launched_minimized_from_args(cli_args.iter());
    let postinstall_arg = launched_postinstall_from_args(cli_args.iter());
    let app_state = AppState::initialize(start_minimized_arg && !postinstall_arg);
    let app_state_for_exit = app_state.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let show_for_postinstall = launched_postinstall_from_args(argv.iter().skip(1));
            if show_for_postinstall || !launched_minimized_from_args(argv.iter().skip(1)) {
                tray::show_main_window(app);
                let st = app.state::<AppState>();
                st.push_log(
                    app,
                    "sys",
                    "sys",
                    "окно",
                    "Активирован уже запущенный экземпляр Nox",
                );
            }
        }))
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_state,
            get_strategies,
            get_logs,
            clear_logs,
            start_engine,
            stop_engine,
            select_strategy,
            set_driver_mode,
            update_setting,
            set_theme,
            set_accent_color,
            set_autostart,
            reset_settings,
            verify_integrity,
            start_alt_benchmark,
            cancel_alt_benchmark,
            mark_intro_shown,
            skip_first_launch_onboarding,
            get_window_display_state,
            get_last_benchmark_report,
            get_available_update,
            open_release_page,
            install_available_update,
            hide_to_tray,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle();
            let state = app.state::<AppState>().inner().clone();
            let snap = state.snapshot();

            tray::setup_tray(handle, &snap)?;

            let hide_on_boot = should_hide_on_boot(
                start_minimized_arg,
                postinstall_arg,
                snap.settings.start_minimized,
            );
            if hide_on_boot {
                state.push_log(
                    handle,
                    "sys",
                    "sys",
                    "старт",
                    "Nox запущен свёрнутым в системный трей",
                );
            } else {
                tray::show_main_window(handle);
            }

            if snap.settings.auto_connect && !snap.should_run_initial_benchmark {
                let handle_clone = handle.clone();
                let state_clone = state.clone();
                std::thread::spawn(move || {
                    let _ = state_clone.start_engine(&handle_clone);
                });
            }

            // Тихий наблюдатель активного VPN-туннеля/прокси для автопаузы без уведомлений
            state.start_vpn_watcher(handle.clone());

            // Фоновая проверка обновлений GitHub Releases при каждом запуске (без автоскачивания)
            {
                let handle_clone = handle.clone();
                let state_clone = state.clone();
                std::thread::spawn(move || {
                    state_clone.check_updates_background(&handle_clone);
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                let state = window.state::<AppState>();
                if state.should_minimize_to_tray() {
                    api.prevent_close();
                    let app = window.app_handle();
                    tray::hide_main_window(app);
                    state.push_log(
                        app,
                        "sys",
                        "sys",
                        "трей",
                        "Окно свёрнуто в область уведомлений",
                    );
                } else {
                    if let Err(err) = state.shutdown_sync() {
                        state.push_log(window.app_handle(), "core", "err", "выход", err);
                    }
                }
            }
            WindowEvent::Focused(true) => {
                let _ = window.app_handle().emit("nox://window-focused", true);
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("не удалось инициализировать приложение Nox");

    app.run(move |_app_handle, event| {
        if let RunEvent::Exit = event {
            let _ = app_state_for_exit.shutdown_sync();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_minimized_cli_flag() {
        assert!(launched_minimized_from_args(["--minimized"]));
        assert!(launched_minimized_from_args(["/MINIMIZED"]));
        assert!(!launched_minimized_from_args(["--other"]));
    }

    #[test]
    fn postinstall_overrides_start_minimized_while_minimized_still_hides() {
        assert!(launched_postinstall_from_args(["--postinstall"]));
        assert!(launched_postinstall_from_args(["/POSTINSTALL"]));
        assert!(!launched_postinstall_from_args(["--minimized"]));

        assert!(!should_hide_on_boot(false, true, true));
        assert!(!should_hide_on_boot(false, true, false));
        assert!(should_hide_on_boot(true, false, false));
        assert!(should_hide_on_boot(true, false, true));
        assert!(should_hide_on_boot(false, false, true));
        assert!(!should_hide_on_boot(false, false, false));
    }

    #[test]
    fn setting_flag_deserializes_supported_flags_and_rejects_removed_flowseal() {
        let game: SettingFlag = serde_json::from_str("\"game_filter\"").expect("deserialize");
        assert_eq!(game, SettingFlag::GameFilter);
        assert_eq!(game.as_str(), "game_filter");

        let yt: SettingFlag =
            serde_json::from_str("\"use_youtube_hostlist\"").expect("deserialize");
        assert_eq!(yt, SettingFlag::UseYoutubeHostlist);
        assert_eq!(yt.as_str(), "use_youtube_hostlist");

        let vp: SettingFlag = serde_json::from_str("\"auto_pause_on_vpn\"").expect("deserialize");
        assert_eq!(vp, SettingFlag::AutoPauseOnVpn);
        assert_eq!(vp.as_str(), "auto_pause_on_vpn");

        assert!(serde_json::from_str::<SettingFlag>("\"discord_voice_flowseal\"").is_err());
    }
}
