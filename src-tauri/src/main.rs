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

use serde::Deserialize;
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};

use crate::engine::AppState;
use crate::models::{
    BenchmarkReport, DriverMode, IntegrityReport, LogEntry, StateSnapshot, StrategyId,
    StrategyInfo, UpdateInfo,
};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SettingFlag {
    AutoConnect,
    MinimizeToTray,
    StartMinimized,
    GameFilter,
    UseYoutubeHostlist,
}

impl SettingFlag {
    fn as_str(self) -> &'static str {
        match self {
            SettingFlag::AutoConnect => "auto_connect",
            SettingFlag::MinimizeToTray => "minimize_to_tray",
            SettingFlag::StartMinimized => "start_minimized",
            SettingFlag::GameFilter => "game_filter",
            SettingFlag::UseYoutubeHostlist => "use_youtube_hostlist",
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
async fn start_engine(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || st.start_engine(&app))
        .await
        .map_err(|e| format!("Внутренняя ошибка задачи запуска: {e}"))?
}

#[tauri::command]
async fn stop_engine(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<StateSnapshot, String> {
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
fn hide_to_tray(app: AppHandle, state: State<'_, AppState>) {
    tray::hide_main_window(&app);
    state.push_log(&app, "sys", "sys", "трей", "Окно свёрнуто в область уведомлений");
}

#[tauri::command]
fn quit_app(app: AppHandle, state: State<'_, AppState>) {
    state.shutdown_sync();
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

fn main() {
    let start_minimized_arg = launched_minimized_from_args(std::env::args().skip(1));
    let app_state = AppState::initialize(start_minimized_arg);
    let app_state_for_exit = app_state.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !launched_minimized_from_args(argv.iter().skip(1)) {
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
            set_autostart,
            reset_settings,
            verify_integrity,
            start_alt_benchmark,
            cancel_alt_benchmark,
            skip_first_launch_onboarding,
            get_last_benchmark_report,
            get_available_update,
            open_release_page,
            hide_to_tray,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle();
            let state = app.state::<AppState>().inner().clone();
            let snap = state.snapshot();

            tray::setup_tray(handle, &snap)?;

            let hide_on_boot = start_minimized_arg || snap.settings.start_minimized;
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

            if snap.settings.auto_connect && !snap.should_run_first_launch_flow {
                let handle_clone = handle.clone();
                let state_clone = state.clone();
                std::thread::spawn(move || {
                    let _ = state_clone.start_engine(&handle_clone);
                });
            }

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
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if state.should_minimize_to_tray() {
                    api.prevent_close();
                    let app = window.app_handle();
                    tray::hide_main_window(app);
                    state.push_log(app, "sys", "sys", "трей", "Окно свёрнуто в область уведомлений");
                } else {
                    state.shutdown_sync();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("не удалось инициализировать приложение Nox");

    app.run(move |_app_handle, event| {
        if let RunEvent::Exit = event {
            app_state_for_exit.shutdown_sync();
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
}
