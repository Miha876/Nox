use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::Local;
use tauri::{AppHandle, Emitter};

use crate::autostart;
use crate::benchmark::{self, HTTPS_TARGETS_COUNT, PING_TARGETS_COUNT, TOTAL_TARGETS_COUNT};
use crate::config;
use crate::integrity::{resolve_engine_dir, verify_engine_integrity};
use crate::models::{
    normalize_accent_color, BenchmarkProgress, BenchmarkReport, DriverMode, EngineStatus,
    IntegrityReport, LogEntry, Settings, StateSnapshot, StrategyId, StrategyInfo,
    StrategyTestResult, ThemeMode, UpdateInfo,
};
use crate::strategies::{
    all_strategies, build_winws2_args_with_exclude, clean_win_path, BUNDLE_COMMIT,
};
use crate::tray;
use crate::updater;
use crate::vpn;

const MAX_LOG_ENTRIES: usize = 300;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for JobHandle {}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
struct JobHandle;

#[cfg(windows)]
fn attach_child_to_job(child: &Child) -> Result<JobHandle, String> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            let err = GetLastError();
            return Err(format!("CreateJobObjectW не удался (код {err})"));
        }

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            let err = GetLastError();
            CloseHandle(job);
            return Err(format!("SetInformationJobObject не удался (код {err})"));
        }

        let assigned = AssignProcessToJobObject(job, child.as_raw_handle());
        if assigned == 0 {
            let err = GetLastError();
            CloseHandle(job);
            return Err(format!("AssignProcessToJobObject не удался (код {err})"));
        }

        Ok(JobHandle(job))
    }
}

#[cfg(not(windows))]
fn attach_child_to_job(_child: &Child) -> Result<JobHandle, String> {
    Ok(JobHandle)
}

fn terminate_child_with_timeout(child: &mut Child, timeout: Duration) -> Result<(), String> {
    match child.try_wait() {
        Ok(Some(_)) => return Ok(()),
        Ok(None) => {}
        Err(e) => return Err(format!("Не удалось проверить состояние процесса: {e}")),
    }

    let kill_res = child.kill();
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    return Err(match kill_res {
                        Err(e) => format!(
                            "Не удалось остановить winws2 ({e}) и процесс не завершился за {} мс",
                            timeout.as_millis()
                        ),
                        Ok(()) => format!(
                            "Процесс winws2 не завершился в течение {} мс",
                            timeout.as_millis()
                        ),
                    });
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("Ошибка ожидания завершения процесса: {e}")),
        }
    }
}

/// Проверяет, запущен ли текущий процесс Nox с повышенными правами (UAC / Администратор).
pub fn is_process_elevated() -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut ret_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut _ as *mut c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            );
            CloseHandle(token);
            ok != 0 && elevation.TokenIsElevated != 0
        }
    }

    #[cfg(not(windows))]
    {
        false
    }
}

struct OwnedProcess {
    child: Child,
    pid: u32,
    generation: u64,
    stopping: Arc<AtomicBool>,
    _job: Option<JobHandle>,
}

type BenchmarkSpawnInfo = (u32, u64, Arc<Mutex<Vec<String>>>);

struct LogStore {
    next_id: u64,
    entries: VecDeque<LogEntry>,
}

impl LogStore {
    fn new() -> Self {
        Self {
            next_id: 1,
            entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
        }
    }

    fn push(
        &mut self,
        category: &str,
        tag_class: &str,
        tag_text: &str,
        message: impl Into<String>,
    ) -> LogEntry {
        let entry = LogEntry {
            id: self.next_id,
            time: Local::now().format("%H:%M:%S").to_string(),
            category: category.to_string(),
            tag_class: tag_class.to_string(),
            tag_text: tag_text.to_string(),
            message: message.into(),
        };
        self.next_id += 1;
        if self.entries.len() >= MAX_LOG_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        entry
    }
}

struct RuntimeState {
    status: EngineStatus,
    pid: Option<u32>,
    started_at_ms: Option<u64>,
    last_error: Option<String>,
    last_exit_code: Option<i32>,
    is_elevated: bool,
    autostart_enabled: bool,
    settings: Settings,
    engine_dir: PathBuf,
    integrity: IntegrityReport,
    generation: u64,
    benchmark_running: bool,
    effective_install_id: String,
    has_saved_settings_on_boot: bool,
    intro_handled_in_session: bool,
    initial_benchmark_handled_in_session: bool,
    last_benchmark_report: Option<BenchmarkReport>,
    available_update: Option<UpdateInfo>,
    desired_active: bool,
    active_vpn_name: Option<String>,
}

/// Возвращает стабильный идентификатор установки для показа заставки:
/// - если рядом с `Nox.exe` есть валидный `nox-install.id`, используется он (новый при каждой установке);
/// - если файл отсутствует (портативный или dev-запуск), используется ключ текущей версии.
pub fn effective_intro_install_id(
    install_id_from_file: Option<&str>,
    current_version: &str,
) -> String {
    match install_id_from_file.filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => format!("version:{current_version}"),
    }
}

/// Определяет, нужно ли показать стартовую заставку при первом видимом показе окна
/// после текущей установки (включая переустановку той же версии поверх старой).
/// Скрытый старт в трей НЕ отменяет показ заставки — она будет показана при открытии окна.
pub fn compute_should_show_intro(
    intro_handled_in_session: bool,
    intro_shown_install_id: Option<&str>,
    effective_install_id: &str,
) -> bool {
    !intro_handled_in_session && intro_shown_install_id != Some(effective_install_id)
}

/// Возвращает `true`, если изменение данного флага влияет на аргументы `winws2.exe`
/// (требует блокировки во время теста ALT и перезапуска активного процесса).
fn setting_flag_affects_engine(flag_name: &str) -> bool {
    matches!(flag_name, "game_filter" | "use_youtube_hostlist")
}

/// Применяет булевый флаг настройки к копии `Settings` и возвращает человекочитаемое имя.
fn apply_setting_flag(
    settings: &mut Settings,
    flag_name: &str,
    value: bool,
) -> Result<&'static str, String> {
    match flag_name {
        "game_filter" => {
            settings.game_filter = value;
            Ok("Обход VPN (WireGuard)")
        }
        "use_youtube_hostlist" => {
            settings.use_youtube_hostlist = value;
            Ok("Усиление для YouTube")
        }
        "auto_pause_on_vpn" => {
            settings.auto_pause_on_vpn = value;
            Ok("Совместимость с VPN")
        }
        "auto_connect" => {
            settings.auto_connect = value;
            Ok("Автозапуск обхода при старте")
        }
        "minimize_to_tray" => {
            settings.minimize_to_tray = value;
            Ok("Сворачивание в трей при закрытии")
        }
        "start_minimized" => {
            settings.start_minimized = value;
            Ok("Запуск свёрнутым в трей")
        }
        _ => Err(format!("Неизвестный параметр настройки: {flag_name}")),
    }
}

/// Разрешает автоприменение победителя только для чистого первичного запуска
/// (без ранее сохранённых настроек и завершённого теста).
fn is_clean_first_run_benchmark_allowed(
    requested_first_run: bool,
    has_saved_settings_on_boot: bool,
    initial_benchmark_completed: bool,
    onboarding_completed_version: Option<&str>,
) -> bool {
    requested_first_run
        && !has_saved_settings_on_boot
        && !initial_benchmark_completed
        && onboarding_completed_version.is_none()
}

/// План действий после завершения последовательного теста 6 стратегий ALT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BenchmarkPostAction {
    auto_apply_winner: bool,
    restore_previous: bool,
    persist_first_run_completion: bool,
    target_strategy_after_run: StrategyId,
    should_start_engine: bool,
}

/// Определяет поведение после теста ALT:
/// - на чистом первом запуске (`is_first_run == true`) автоматически применяет лучшую стратегию;
/// - при повторном ручном тесте (`is_first_run == false`) всегда восстанавливает прежний ALT
///   и активность, а лучший профиль по HTTPS только рекомендует в отчёте.
fn decide_benchmark_post_action(
    is_first_run: bool,
    winner_id: Option<StrategyId>,
    prev_strategy: StrategyId,
    prev_was_active: bool,
) -> BenchmarkPostAction {
    if is_first_run {
        if let Some(best_id) = winner_id {
            BenchmarkPostAction {
                auto_apply_winner: true,
                restore_previous: false,
                persist_first_run_completion: true,
                target_strategy_after_run: best_id,
                should_start_engine: true,
            }
        } else {
            BenchmarkPostAction {
                auto_apply_winner: false,
                restore_previous: true,
                persist_first_run_completion: true,
                target_strategy_after_run: prev_strategy,
                should_start_engine: prev_was_active,
            }
        }
    } else {
        BenchmarkPostAction {
            auto_apply_winner: false,
            restore_previous: true,
            persist_first_run_completion: false,
            target_strategy_after_run: prev_strategy,
            should_start_engine: prev_was_active,
        }
    }
}

/// Определяет, нужно ли запускать первичный автоподбор стратегий ALT после заставки.
/// Выполняется только на чистом запуске без ранее сохранённых настроек и завершённого теста.
/// При обновлении или переустановке поверх сохранённого выбора повторный автотест не запускается.
pub fn compute_should_run_initial_benchmark(
    initial_benchmark_handled_in_session: bool,
    has_saved_settings_on_boot: bool,
    initial_benchmark_completed: bool,
    onboarding_completed_version: Option<&str>,
) -> bool {
    !initial_benchmark_handled_in_session
        && !has_saved_settings_on_boot
        && !initial_benchmark_completed
        && onboarding_completed_version.is_none()
}

impl RuntimeState {
    fn snapshot(&self) -> StateSnapshot {
        let integrity_summary = if self.integrity.ok {
            format!(
                "Проверено файлов: {} ({})",
                self.integrity.checked_files, self.integrity.source
            )
        } else if let Some(first) = self.integrity.errors.first() {
            first.clone()
        } else {
            "Проверка целостности не пройдена".to_string()
        };

        let should_show_intro = compute_should_show_intro(
            self.intro_handled_in_session,
            self.settings.intro_shown_install_id.as_deref(),
            &self.effective_install_id,
        );

        let should_run_initial_benchmark = compute_should_run_initial_benchmark(
            self.initial_benchmark_handled_in_session,
            self.has_saved_settings_on_boot,
            self.settings.initial_benchmark_completed,
            self.settings.onboarding_completed_version.as_deref(),
        );

        StateSnapshot {
            status: self.status,
            pid: self.pid,
            started_at_ms: self.started_at_ms,
            last_error: self.last_error.clone(),
            last_exit_code: self.last_exit_code,
            is_elevated: self.is_elevated,
            autostart_enabled: self.autostart_enabled,
            settings: self.settings.clone(),
            integrity_ok: self.integrity.ok,
            integrity_summary,
            engine_dir: clean_win_path(&self.engine_dir),
            app_version: APP_VERSION.to_string(),
            bundle_commit: BUNDLE_COMMIT.to_string(),
            benchmark_running: self.benchmark_running,
            should_show_intro,
            should_run_initial_benchmark,
            has_benchmark_report: self.last_benchmark_report.is_some(),
            active_vpn_name: self.active_vpn_name.clone(),
        }
    }
}

/// Потокобезопасное состояние приложения Nox и менеджер дочернего процесса `winws2.exe`.
/// Порядок блокировок (для исключения взаимных блокировок):
/// `engine_op_lock` -> `settings_persist_lock` -> `inner` / `process` / `logs`.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<RuntimeState>>,
    process: Arc<Mutex<Option<OwnedProcess>>>,
    logs: Arc<Mutex<LogStore>>,
    benchmark_cancel: Arc<AtomicBool>,
    update_in_progress: Arc<AtomicBool>,
    engine_op_lock: Arc<Mutex<()>>,
    settings_persist_lock: Arc<Mutex<()>>,
}

struct UpdateInProgressGuard {
    flag: Arc<AtomicBool>,
}

impl UpdateInProgressGuard {
    fn acquire(flag: &Arc<AtomicBool>) -> Result<Self, String> {
        if flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("Обновление Nox уже выполняется — дождитесь завершения".to_string());
        }
        Ok(Self {
            flag: Arc::clone(flag),
        })
    }
}

impl Drop for UpdateInProgressGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

struct BenchmarkRunGuard {
    state: AppState,
    app: AppHandle,
    armed: bool,
}

impl BenchmarkRunGuard {
    fn new(state: AppState, app: AppHandle) -> Self {
        Self {
            state,
            app,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for BenchmarkRunGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.state.stop_child_only();
            {
                let mut st = self
                    .state
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                st.benchmark_running = false;
            }
            self.state.emit_state(&self.app);
        }
    }
}

impl AppState {
    pub fn initialize(_launched_minimized_arg: bool) -> Self {
        let loaded = config::load_settings_state();
        let settings = loaded.settings;
        let cfg_warning = loaded.warning;
        let has_saved_settings_on_boot = loaded.existed_on_disk;
        let install_id_from_file = config::read_install_id_near_exe();
        let effective_install_id =
            effective_intro_install_id(install_id_from_file.as_deref(), APP_VERSION);

        let engine_dir = resolve_engine_dir().unwrap_or_else(|_| PathBuf::from("engine"));
        let integrity = verify_engine_integrity(&engine_dir);
        let is_elevated = is_process_elevated();
        let autostart_enabled = autostart::is_autostart_enabled();

        let state = Self {
            inner: Arc::new(Mutex::new(RuntimeState {
                status: EngineStatus::Idle,
                pid: None,
                started_at_ms: None,
                last_error: None,
                last_exit_code: None,
                is_elevated,
                autostart_enabled,
                settings,
                engine_dir,
                integrity: integrity.clone(),
                generation: 0,
                benchmark_running: false,
                effective_install_id,
                has_saved_settings_on_boot,
                intro_handled_in_session: false,
                initial_benchmark_handled_in_session: false,
                last_benchmark_report: None,
                available_update: None,
                desired_active: false,
                active_vpn_name: None,
            })),
            process: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(LogStore::new())),
            benchmark_cancel: Arc::new(AtomicBool::new(false)),
            update_in_progress: Arc::new(AtomicBool::new(false)),
            engine_op_lock: Arc::new(Mutex::new(())),
            settings_persist_lock: Arc::new(Mutex::new(())),
        };

        state.push_log_internal(
            None,
            "sys",
            "sys",
            "Nox",
            format!(
                "Клиент Nox v{APP_VERSION} готов (zapret-win-bundle {})",
                &BUNDLE_COMMIT[..10]
            ),
        );

        if let Some(warn) = cfg_warning {
            state.push_log_internal(None, "sys", "warn", "конфиг", warn);
        }

        if !is_elevated {
            state.push_log_internal(
                None,
                "sys",
                "warn",
                "UAC",
                "Запущено без прав администратора — WinDivert и Планировщик заданий требуют повышения прав",
            );
        }

        if integrity.ok {
            state.push_log_internal(
                None,
                "core",
                "ok",
                "SHA-256",
                format!(
                    "Целостность комплекта winws2 подтверждена ({} файлов, источник: {})",
                    integrity.checked_files, integrity.source
                ),
            );
        } else {
            let reason = integrity
                .errors
                .first()
                .cloned()
                .unwrap_or_else(|| "Комплект winws2 не прошёл проверку".to_string());
            state.push_log_internal(None, "core", "warn", "SHA-256", reason);
        }

        state
    }

    pub fn snapshot(&self) -> StateSnapshot {
        self.inner.lock().expect("runtime lock poisoned").snapshot()
    }

    pub fn should_minimize_to_tray(&self) -> bool {
        self.inner
            .lock()
            .expect("runtime lock poisoned")
            .settings
            .minimize_to_tray
    }

    pub fn is_benchmark_running(&self) -> bool {
        self.inner
            .lock()
            .expect("runtime lock poisoned")
            .benchmark_running
    }

    pub fn last_benchmark_report(&self) -> Option<BenchmarkReport> {
        self.inner
            .lock()
            .expect("runtime lock poisoned")
            .last_benchmark_report
            .clone()
    }

    pub fn available_update(&self) -> Option<UpdateInfo> {
        self.inner
            .lock()
            .expect("runtime lock poisoned")
            .available_update
            .clone()
    }

    fn ensure_not_benchmarking(&self) -> Result<(), String> {
        if self.is_benchmark_running() {
            return Err(
                "Идёт тестирование стратегий ALT — дождитесь завершения или отмените тест"
                    .to_string(),
            );
        }
        Ok(())
    }

    pub fn logs(&self) -> Vec<LogEntry> {
        self.logs
            .lock()
            .expect("logs lock poisoned")
            .entries
            .iter()
            .cloned()
            .collect()
    }

    pub fn clear_logs(&self) {
        self.logs
            .lock()
            .expect("logs lock poisoned")
            .entries
            .clear();
    }

    pub fn push_log(
        &self,
        app: &AppHandle,
        category: &str,
        tag_class: &str,
        tag_text: &str,
        message: impl Into<String>,
    ) {
        self.push_log_internal(Some(app), category, tag_class, tag_text, message);
    }

    fn push_log_internal(
        &self,
        app: Option<&AppHandle>,
        category: &str,
        tag_class: &str,
        tag_text: &str,
        message: impl Into<String>,
    ) {
        let entry = self
            .logs
            .lock()
            .expect("logs lock poisoned")
            .push(category, tag_class, tag_text, message);
        if let Some(handle) = app {
            let _ = handle.emit("nox://log", &entry);
        }
    }

    pub fn emit_state(&self, app: &AppHandle) {
        let snap = self.snapshot();
        let _ = app.emit("nox://state", &snap);
        tray::refresh_tray(app, &snap);
    }

    pub fn verify_integrity(&self, app: &AppHandle) -> IntegrityReport {
        let engine_dir = self
            .inner
            .lock()
            .expect("runtime lock poisoned")
            .engine_dir
            .clone();
        let report = verify_engine_integrity(&engine_dir);

        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.integrity = report.clone();
        }

        if report.ok {
            self.push_log(
                app,
                "core",
                "ok",
                "SHA-256",
                format!(
                    "Проверка пройдена: {} файлов подтверждены ({})",
                    report.checked_files, report.source
                ),
            );
        } else {
            for err in &report.errors {
                self.push_log(app, "core", "err", "SHA-256", err.clone());
            }
        }

        self.emit_state(app);
        report
    }

    /// Запускает собственный дочерний процесс `winws2.exe` после строгой проверки целостности.
    pub fn start_engine(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;
        self.start_engine_inner(app)
    }

    fn start_engine_inner(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        // Если уже работает наш процесс — предварительно остановим его чисто
        if self.has_running_process() {
            self.stop_engine_inner(app)?;
        }

        let (engine_dir, settings, is_elevated, generation) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.generation += 1;
            st.desired_active = true;
            st.status = EngineStatus::Connecting;
            st.last_error = None;
            st.last_exit_code = None;
            st.active_vpn_name = None;
            (
                st.engine_dir.clone(),
                st.settings.clone(),
                st.is_elevated,
                st.generation,
            )
        };
        self.emit_state(app);

        // Тихая автопауза при реально активном VPN-туннеле или системном прокси — без уведомлений
        if settings.auto_pause_on_vpn {
            if let Some(vpn_name) = vpn::detect_active_vpn(settings.game_filter) {
                {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    if st.generation != generation {
                        return Ok(st.snapshot());
                    }
                    st.status = EngineStatus::Paused;
                    st.pid = None;
                    st.started_at_ms = None;
                    st.active_vpn_name = Some(vpn_name.clone());
                }
                self.push_log(
                    app,
                    "sys",
                    "sys",
                    "VPN",
                    format!("Активен {vpn_name} — Nox на паузе, включится автоматически после отключения"),
                );
                self.emit_state(app);
                return Ok(self.snapshot());
            }
        }

        if cfg!(windows) && !is_elevated {
            let msg =
                "Для запуска winws2 и драйвера WinDivert требуются права администратора (UAC)"
                    .to_string();
            return self.fail_start(app, msg, None);
        }

        // Обязательная SHA-256 проверка файлов перед каждым запуском
        let report = verify_engine_integrity(&engine_dir);
        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.integrity = report.clone();
        }
        if !report.ok {
            let detail = report
                .errors
                .first()
                .cloned()
                .unwrap_or_else(|| "Нарушена целостность файлов комплекта winws2".to_string());
            return self.fail_start(
                app,
                format!("Запуск заблокирован проверкой целостности: {detail}"),
                None,
            );
        }

        let ipset_exclude = match config::ensure_vpn_exclude_ipset() {
            Ok(p) => p,
            Err(e) => {
                return self.fail_start(
                    app,
                    format!(
                        "Не удалось подготовить файл исключений VPN ({}): {e}. Запуск отменён для безопасной совместимости с VPN.",
                        config::VPN_EXCLUDE_IPSET_FILENAME
                    ),
                    None,
                );
            }
        };

        let winws2_exe = engine_dir.join("winws2.exe");
        let args = build_winws2_args_with_exclude(&engine_dir, &settings, Some(&ipset_exclude));

        self.push_log(
            app,
            "core",
            "core",
            "winws2",
            format!(
                "Запуск профиля {} ({})",
                settings.strategy_id.display_name(),
                settings.driver_mode.label()
            ),
        );

        let mut cmd = Command::new(&winws2_exe);
        cmd.current_dir(&engine_dir)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return self.fail_start(app, format!("Не удалось запустить winws2.exe: {e}"), None);
            }
        };

        let pid = child.id();
        let job = match attach_child_to_job(&child) {
            Ok(j) => Some(j),
            Err(job_err) => {
                let kill_note =
                    match terminate_child_with_timeout(&mut child, Duration::from_secs(2)) {
                        Ok(()) => String::new(),
                        Err(k_err) => format!("; завершение дочернего процесса: {k_err}"),
                    };
                return self.fail_start(
                    app,
                    format!(
                        "Не удалось привязать winws2 к Windows Job Object: {job_err}{kill_note}"
                    ),
                    None,
                );
            }
        };
        let stopping = Arc::new(AtomicBool::new(false));
        let recent_stderr: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        if let Some(stdout) = child.stdout.take() {
            self.spawn_stream_reader(app.clone(), stdout, false, Arc::clone(&recent_stderr));
        }
        if let Some(stderr) = child.stderr.take() {
            self.spawn_stream_reader(app.clone(), stderr, true, Arc::clone(&recent_stderr));
        }

        {
            let mut slot = self.process.lock().expect("process lock poisoned");
            *slot = Some(OwnedProcess {
                child,
                pid,
                generation,
                stopping: Arc::clone(&stopping),
                _job: job,
            });
        }

        // Проверяем, что процесс не упал на старте (ошибка WinDivert, прав или фильтра)
        for _ in 0..4 {
            thread::sleep(Duration::from_millis(100));
            let early_exit = {
                let mut slot = self.process.lock().expect("process lock poisoned");
                match slot.as_mut() {
                    Some(proc_ref) if proc_ref.generation == generation => {
                        match proc_ref.child.try_wait() {
                            Ok(Some(status)) => {
                                *slot = None;
                                Some(status.code())
                            }
                            Ok(None) => None,
                            Err(_) => None,
                        }
                    }
                    _ => return Err("Запуск winws2 был прерван".to_string()),
                }
            };

            if let Some(code) = early_exit {
                thread::sleep(Duration::from_millis(60));
                let stderr_hint = recent_stderr
                    .lock()
                    .ok()
                    .and_then(|lines| lines.last().cloned())
                    .unwrap_or_default();
                let code_str = code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "неизвестно".to_string());
                let msg = if stderr_hint.is_empty() {
                    format!("winws2 завершился при запуске (код {code_str})")
                } else {
                    format!("winws2 завершился при запуске (код {code_str}): {stderr_hint}")
                };
                return self.fail_start(app, msg, code);
            }
        }

        let started_ms = now_epoch_ms();
        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            if st.generation != generation {
                return Ok(st.snapshot());
            }
            st.status = EngineStatus::Active;
            st.pid = Some(pid);
            st.started_at_ms = Some(started_ms);
            st.last_error = None;
            st.last_exit_code = None;
            st.active_vpn_name = None;
        }

        self.push_log(
            app,
            "core",
            "ok",
            "активно",
            format!("Процесс winws2 запущен (PID {pid})"),
        );
        self.emit_state(app);
        self.spawn_exit_monitor(app.clone(), generation, pid);

        Ok(self.snapshot())
    }

    fn fail_start(
        &self,
        app: &AppHandle,
        message: String,
        exit_code: Option<i32>,
    ) -> Result<StateSnapshot, String> {
        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.status = EngineStatus::Error;
            st.pid = None;
            st.started_at_ms = None;
            st.last_error = Some(message.clone());
            st.last_exit_code = exit_code;
            st.desired_active = false;
            st.active_vpn_name = None;
        }
        self.push_log(app, "core", "err", "ошибка", message.clone());
        self.emit_state(app);
        Err(message)
    }

    fn spawn_stream_reader<R: std::io::Read + Send + 'static>(
        &self,
        app: AppHandle,
        reader: R,
        is_stderr: bool,
        recent_stderr: Arc<Mutex<Vec<String>>>,
    ) {
        let state = self.clone();
        thread::spawn(move || {
            let mut buf_reader = BufReader::new(reader);
            let mut line_bytes = Vec::new();
            loop {
                line_bytes.clear();
                match buf_reader.read_until(b'\n', &mut line_bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&line_bytes).trim().to_string();
                        if text.is_empty() {
                            continue;
                        }
                        if is_stderr {
                            if let Ok(mut list) = recent_stderr.lock() {
                                if list.len() >= 12 {
                                    list.remove(0);
                                }
                                list.push(text.clone());
                            }
                            state.push_log(&app, "core", "warn", "stderr", text);
                        } else {
                            state.push_log(&app, "core", "core", "winws2", text);
                        }
                    }
                }
            }
        });
    }

    fn spawn_exit_monitor(&self, app: AppHandle, generation: u64, pid: u32) {
        let state = self.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(250));

            let exited = {
                let mut slot = state.process.lock().expect("process lock poisoned");
                match slot.as_mut() {
                    Some(proc_ref) if proc_ref.generation == generation => {
                        match proc_ref.child.try_wait() {
                            Ok(Some(status)) => {
                                let was_stopping = proc_ref.stopping.load(Ordering::SeqCst);
                                *slot = None;
                                Some((status.code(), was_stopping))
                            }
                            Ok(None) => None,
                            Err(_) => {
                                let was_stopping = proc_ref.stopping.load(Ordering::SeqCst);
                                *slot = None;
                                Some((None, was_stopping))
                            }
                        }
                    }
                    _ => return,
                }
            };

            if let Some((code, was_stopping)) = exited {
                if was_stopping {
                    return;
                }
                let code_str = code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "неизвестно".to_string());
                let msg =
                    format!("Процесс winws2 (PID {pid}) неожиданно завершился (код {code_str})");
                {
                    let mut st = state.inner.lock().expect("runtime lock poisoned");
                    if st.generation != generation {
                        return;
                    }
                    st.status = EngineStatus::Error;
                    st.pid = None;
                    st.started_at_ms = None;
                    st.last_error = Some(msg.clone());
                    st.last_exit_code = code;
                    st.desired_active = false;
                    st.active_vpn_name = None;
                }
                state.push_log(&app, "core", "err", "сбой", msg);
                state.emit_state(&app);
                return;
            }
        });
    }

    /// Останавливает ТОЛЬКО собственный дочерний процесс `winws2.exe`.
    pub fn stop_engine(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;
        self.stop_engine_inner(app)
    }

    fn stop_engine_inner(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        match self.stop_child_only() {
            Ok(stopped_pid) => {
                {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.generation += 1;
                    st.status = EngineStatus::Idle;
                    st.pid = None;
                    st.started_at_ms = None;
                    st.last_error = None;
                    st.last_exit_code = None;
                    st.desired_active = false;
                    st.active_vpn_name = None;
                }

                if let Some(pid) = stopped_pid {
                    self.push_log(
                        app,
                        "core",
                        "warn",
                        "стоп",
                        format!("Процесс winws2 (PID {pid}) остановлен"),
                    );
                }

                self.emit_state(app);
                Ok(self.snapshot())
            }
            Err(err) => {
                {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.generation += 1;
                    st.status = EngineStatus::Error;
                    st.last_error = Some(err.clone());
                    st.desired_active = false;
                    st.active_vpn_name = None;
                }
                self.push_log(app, "core", "err", "стоп", err.clone());
                self.emit_state(app);
                Err(err)
            }
        }
    }

    /// Фоновый наблюдатель активных VPN-туннелей/прокси: тихо ставит Nox на паузу,
    /// пока VPN подключён, и автоматически возобновляет обход после отключения VPN.
    pub fn start_vpn_watcher(&self, app: AppHandle) {
        let state = self.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_millis(1500));

            let Ok(_op) = state.engine_op_lock.try_lock() else {
                continue;
            };

            let (status, desired_active, auto_pause, ignore_wg, bench, prev_vpn) = {
                let st = state
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (
                    st.status,
                    st.desired_active,
                    st.settings.auto_pause_on_vpn,
                    st.settings.game_filter,
                    st.benchmark_running,
                    st.active_vpn_name.clone(),
                )
            };

            if bench || !desired_active || !auto_pause {
                continue;
            }

            let active_vpn = vpn::detect_active_vpn(ignore_wg);
            match (status, active_vpn) {
                (EngineStatus::Active, Some(vpn_name)) => {
                    if let Err(stop_err) = state.stop_child_only() {
                        {
                            let mut st = state
                                .inner
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            st.generation += 1;
                            st.status = EngineStatus::Error;
                            st.last_error = Some(stop_err.clone());
                            st.desired_active = false;
                        }
                        state.push_log(&app, "core", "err", "VPN", stop_err);
                        state.emit_state(&app);
                        continue;
                    }
                    {
                        let mut st = state
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        st.generation += 1;
                        st.status = EngineStatus::Paused;
                        st.pid = None;
                        st.started_at_ms = None;
                        st.active_vpn_name = Some(vpn_name.clone());
                    }
                    state.push_log(
                        &app,
                        "sys",
                        "sys",
                        "VPN",
                        format!("Активен {vpn_name} — Nox на паузе, чтобы не мешать VPN"),
                    );
                    state.emit_state(&app);
                }
                (EngineStatus::Paused, None) => {
                    state.push_log(
                        &app,
                        "sys",
                        "ok",
                        "VPN",
                        "VPN отключён — автоматическое возобновление обхода",
                    );
                    let _ = state.start_engine_inner(&app);
                }
                (EngineStatus::Paused, Some(vpn_name))
                    if prev_vpn.as_deref() != Some(vpn_name.as_str()) =>
                {
                    let mut st = state
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    st.active_vpn_name = Some(vpn_name);
                    drop(st);
                    state.emit_state(&app);
                }
                _ => {}
            }
        });
    }

    /// Тихая синхронизированная остановка собственного процесса при завершении Nox.
    pub fn shutdown_sync(&self) -> Result<(), String> {
        self.benchmark_cancel.store(true, Ordering::SeqCst);
        let _op = self
            .engine_op_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match self.stop_child_only() {
            Ok(_) => Ok(()),
            Err(_first_err) => self.stop_child_only().map(|_| ()),
        }
    }

    fn stop_child_only(&self) -> Result<Option<u32>, String> {
        self.stop_child_only_with_timeout(Duration::from_secs(3))
    }

    fn stop_child_only_with_timeout(&self, timeout: Duration) -> Result<Option<u32>, String> {
        let taken = {
            let mut slot = self.process.lock().expect("process lock poisoned");
            slot.take()
        };

        if let Some(OwnedProcess {
            mut child,
            pid,
            generation,
            stopping,
            _job,
        }) = taken
        {
            stopping.store(true, Ordering::SeqCst);
            // Закрываем Windows Job Object (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE), затем проверяем выход.
            drop(_job);
            match terminate_child_with_timeout(&mut child, timeout) {
                Ok(()) => Ok(Some(pid)),
                Err(e) => {
                    // ВАЖНО: возвращаем процесс обратно в слот до подтверждения завершения,
                    // чтобы Nox не потерял контроль и не запустил второй экземпляр winws2.exe.
                    let mut slot = self.process.lock().expect("process lock poisoned");
                    *slot = Some(OwnedProcess {
                        child,
                        pid,
                        generation,
                        stopping,
                        _job: None,
                    });
                    Err(format!(
                        "Процесс winws2 (PID {pid}) не удалось остановить: {e}"
                    ))
                }
            }
        } else {
            Ok(None)
        }
    }

    fn check_benchmark_child_exited(&self, expected_generation: u64) -> Option<Option<i32>> {
        let mut slot = self.process.lock().expect("process lock poisoned");
        match slot.as_mut() {
            Some(proc_ref) if proc_ref.generation == expected_generation => {
                match proc_ref.child.try_wait() {
                    Ok(Some(status)) => {
                        *slot = None;
                        Some(status.code())
                    }
                    Ok(None) => None,
                    Err(_) => {
                        *slot = None;
                        Some(None)
                    }
                }
            }
            _ => Some(None),
        }
    }

    pub fn has_running_process(&self) -> bool {
        self.process
            .lock()
            .expect("process lock poisoned")
            .is_some()
    }

    /// Атомарно сохраняет обновлённые настройки на диск до фиксации в памяти,
    /// исключая гонки записи между параллельными командами.
    fn persist_settings<F, R>(&self, build_next: F) -> Result<(Settings, R), String>
    where
        F: FnOnce(&RuntimeState) -> Result<(Settings, R), String>,
    {
        let _persist = self
            .settings_persist_lock
            .lock()
            .expect("settings persist lock poisoned");
        let (next_settings, extra) = {
            let st = self.inner.lock().expect("runtime lock poisoned");
            build_next(&st)?
        };
        config::save_settings(&next_settings)?;
        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.settings = next_settings.clone();
        }
        Ok((next_settings, extra))
    }

    pub fn select_strategy(
        &self,
        app: &AppHandle,
        strategy_id: StrategyId,
    ) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;

        let (_, (changed, was_active)) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            let changed = next.strategy_id != strategy_id;
            next.strategy_id = strategy_id;
            // Ручной выбор профиля фиксирует пользовательский выбор, чтобы автотест
            // не перезаписал его позже; ID показанной заставки при этом не трогаем.
            next.initial_benchmark_completed = true;
            if next.onboarding_completed_version.is_none() {
                next.onboarding_completed_version = Some(APP_VERSION.to_string());
            }
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            Ok((next, (changed, active)))
        })?;

        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.initial_benchmark_handled_in_session = true;
            if changed && !was_active && st.status == EngineStatus::Error {
                st.status = EngineStatus::Idle;
                st.last_error = None;
                st.last_exit_code = None;
            }
        }

        if changed {
            self.push_log(
                app,
                "sys",
                "sys",
                "профиль",
                format!("Выбрана стратегия {}", strategy_id.display_name()),
            );
            if was_active {
                self.push_log(
                    app,
                    "core",
                    "warn",
                    "перезапуск",
                    format!(
                        "Перезапуск winws2 со стратегией {}",
                        strategy_id.display_name()
                    ),
                );
                return self.start_engine_inner(app);
            }
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn set_driver_mode(
        &self,
        app: &AppHandle,
        driver_mode: DriverMode,
    ) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;

        let (_, (changed, was_active)) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            let changed = next.driver_mode != driver_mode;
            next.driver_mode = driver_mode;
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            Ok((next, (changed, active)))
        })?;

        if changed {
            self.push_log(
                app,
                "sys",
                "sys",
                "WinDivert",
                format!("Профиль перехвата: {}", driver_mode.label()),
            );
            if was_active {
                return self.start_engine_inner(app);
            }
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn update_flag(
        &self,
        app: &AppHandle,
        flag_name: &str,
        value: bool,
    ) -> Result<StateSnapshot, String> {
        let affects_engine = setting_flag_affects_engine(flag_name);
        if affects_engine {
            self.ensure_not_benchmarking()?;
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
            self.ensure_not_benchmarking()?;

            let (_, (changed, restart_needed, label)) = self.persist_settings(|st| {
                let mut next = st.settings.clone();
                let label = apply_setting_flag(&mut next, flag_name, value)?;
                let changed = next != st.settings;
                let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
                Ok((next, (changed, active, label)))
            })?;

            self.push_log(
                app,
                "sys",
                "sys",
                "параметр",
                format!(
                    "{label}: {}",
                    if value {
                        "включено"
                    } else {
                        "выключено"
                    }
                ),
            );

            if changed && restart_needed {
                return self.start_engine_inner(app);
            }

            self.emit_state(app);
            return Ok(self.snapshot());
        }

        let (_, label) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            let label = apply_setting_flag(&mut next, flag_name, value)?;
            Ok((next, label))
        })?;

        self.push_log(
            app,
            "sys",
            "sys",
            "параметр",
            format!(
                "{label}: {}",
                if value {
                    "включено"
                } else {
                    "выключено"
                }
            ),
        );

        if flag_name == "auto_pause_on_vpn" && !self.is_benchmark_running() {
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
            let (status, desired_active, ignore_wg) = {
                let st = self.inner.lock().expect("runtime lock poisoned");
                (st.status, st.desired_active, st.settings.game_filter)
            };
            if desired_active && !value && status == EngineStatus::Paused {
                return self.start_engine_inner(app);
            }
            if desired_active && value && status == EngineStatus::Active {
                if let Some(vpn_name) = vpn::detect_active_vpn(ignore_wg) {
                    if let Err(stop_err) = self.stop_child_only() {
                        {
                            let mut st = self.inner.lock().expect("runtime lock poisoned");
                            st.generation += 1;
                            st.status = EngineStatus::Error;
                            st.last_error = Some(stop_err.clone());
                            st.desired_active = false;
                        }
                        self.push_log(app, "core", "err", "VPN", stop_err.clone());
                        self.emit_state(app);
                        return Err(stop_err);
                    }
                    {
                        let mut st = self.inner.lock().expect("runtime lock poisoned");
                        st.generation += 1;
                        st.status = EngineStatus::Paused;
                        st.pid = None;
                        st.started_at_ms = None;
                        st.active_vpn_name = Some(vpn_name.clone());
                    }
                    self.push_log(
                        app,
                        "sys",
                        "sys",
                        "VPN",
                        format!("Активен {vpn_name} — Nox на паузе, чтобы не мешать VPN"),
                    );
                }
            }
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn set_theme(&self, app: &AppHandle, theme: ThemeMode) -> Result<StateSnapshot, String> {
        let (_, changed) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            let changed = next.theme != theme;
            next.theme = theme;
            Ok((next, changed))
        })?;

        if changed {
            self.push_log(
                app,
                "sys",
                "sys",
                "оформление",
                format!("Тема оформления: {}", theme.label()),
            );
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn set_accent_color(
        &self,
        app: &AppHandle,
        accent_color: String,
    ) -> Result<StateSnapshot, String> {
        let normalized = normalize_accent_color(&accent_color)
            .ok_or_else(|| "Некорректный цвет акцента (ожидается формат #RRGGBB)".to_string())?;

        let (_, changed) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            let changed = next.accent_color != normalized;
            next.accent_color = normalized.clone();
            Ok((next, changed))
        })?;

        if changed {
            self.push_log(
                app,
                "sys",
                "sys",
                "оформление",
                format!("Цвет акцента: {normalized}"),
            );
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn set_autostart(
        &self,
        app: &AppHandle,
        enabled: bool,
        consent_confirmed: bool,
    ) -> Result<StateSnapshot, String> {
        let next_state = autostart::set_autostart(enabled, consent_confirmed)?;
        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.autostart_enabled = next_state;
        }
        self.push_log(
            app,
            "sys",
            if next_state { "ok" } else { "warn" },
            "автозагрузка",
            if next_state {
                "Создана задача Планировщика заданий NoxAutostart (запуск свёрнутым --minimized)"
            } else {
                "Задача Планировщика заданий NoxAutostart удалена"
            },
        );
        self.emit_state(app);
        Ok(self.snapshot())
    }

    pub fn reset_settings(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;

        let (_, was_active) = self.persist_settings(|st| {
            let defaults = Settings {
                onboarding_completed_version: st.settings.onboarding_completed_version.clone(),
                intro_shown_install_id: st.settings.intro_shown_install_id.clone(),
                initial_benchmark_completed: st.settings.initial_benchmark_completed,
                ..Settings::default()
            };
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            Ok((defaults, active))
        })?;

        self.push_log(
            app,
            "sys",
            "warn",
            "сброс",
            "Параметры клиента возвращены к значениям по умолчанию (ALT · TCP + QUIC)",
        );

        if was_active {
            return self.start_engine_inner(app);
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    /// Фиксирует факт показа стартовой заставки для текущей установки отдельно от статуса теста ALT.
    pub fn mark_intro_shown(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        let already_recorded = {
            let st = self.inner.lock().expect("runtime lock poisoned");
            st.intro_handled_in_session
                && st.settings.intro_shown_install_id.as_deref()
                    == Some(st.effective_install_id.as_str())
        };
        if already_recorded {
            return Ok(self.snapshot());
        }

        self.persist_settings(|st| {
            let mut next = st.settings.clone();
            next.intro_shown_install_id = Some(st.effective_install_id.clone());
            Ok((next, ()))
        })?;

        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.intro_handled_in_session = true;
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }

    /// Завершает сценарий первичного запуска при ручном пропуске пользователем.
    pub fn skip_first_launch_onboarding(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        let (_, should_autoconnect) = self.persist_settings(|st| {
            let mut next = st.settings.clone();
            next.intro_shown_install_id = Some(st.effective_install_id.clone());
            next.initial_benchmark_completed = true;
            next.onboarding_completed_version = Some(APP_VERSION.to_string());
            let should_ac = next.auto_connect
                && !st.benchmark_running
                && matches!(st.status, EngineStatus::Idle);
            Ok((next, should_ac))
        })?;

        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.intro_handled_in_session = true;
            st.initial_benchmark_handled_in_session = true;
        }

        self.push_log(
            app,
            "sys",
            "sys",
            "старт",
            "Автоматический подбор ALT при первом запуске пропущен пользователем",
        );
        self.emit_state(app);

        if should_autoconnect {
            let app_clone = app.clone();
            let st_clone = self.clone();
            thread::spawn(move || {
                let _ = st_clone.start_engine(&app_clone);
            });
        }

        Ok(self.snapshot())
    }

    /// Запрашивает отмену текущего тестирования стратегий ALT.
    pub fn cancel_alt_benchmark(&self, app: &AppHandle) -> Result<(), String> {
        if !self.is_benchmark_running() {
            return Ok(());
        }
        self.benchmark_cancel.store(true, Ordering::SeqCst);
        self.push_log(
            app,
            "sys",
            "warn",
            "тест ALT",
            "Запрошена отмена тестирования — восстанавливаем прежний профиль…",
        );
        Ok(())
    }

    /// Запускает последовательный реальный тест всех 6 стратегий ALT в фоне.
    pub fn start_alt_benchmark(&self, app: &AppHandle, is_first_run: bool) -> Result<(), String> {
        let (
            effective_first_run,
            prev_strategy,
            prev_was_active,
            base_settings,
            engine_dir,
            is_elevated,
        ) = {
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            if st.benchmark_running {
                return Err("Тестирование стратегий ALT уже выполняется".to_string());
            }

            let effective_first_run = is_clean_first_run_benchmark_allowed(
                is_first_run,
                st.has_saved_settings_on_boot,
                st.settings.initial_benchmark_completed,
                st.settings.onboarding_completed_version.as_deref(),
            );
            let prev_strategy = st.settings.strategy_id;
            let prev_was_active = st.desired_active
                || matches!(
                    st.status,
                    EngineStatus::Active | EngineStatus::Connecting | EngineStatus::Paused
                );
            let base_settings = st.settings.clone();
            let engine_dir = st.engine_dir.clone();
            let is_elevated = st.is_elevated;

            st.benchmark_running = true;
            if effective_first_run {
                st.initial_benchmark_handled_in_session = true;
            }
            st.generation += 1;
            st.status = EngineStatus::Idle;
            st.pid = None;
            st.started_at_ms = None;
            st.last_error = None;
            st.last_exit_code = None;
            st.active_vpn_name = None;
            self.benchmark_cancel.store(false, Ordering::SeqCst);
            drop(st);

            if let Err(stop_err) = self.stop_child_only() {
                {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.benchmark_running = false;
                    st.status = EngineStatus::Error;
                    st.last_error = Some(stop_err.clone());
                }
                self.push_log(app, "core", "err", "тест ALT", stop_err.clone());
                self.emit_state(app);
                return Err(stop_err);
            }
            (
                effective_first_run,
                prev_strategy,
                prev_was_active,
                base_settings,
                engine_dir,
                is_elevated,
            )
        };

        self.push_log(
            app,
            "sys",
            "sys",
            "тест ALT",
            format!(
                "Запуск последовательного теста 6 стратегий ALT ({} целей: {} HTTPS + {} ping)",
                TOTAL_TARGETS_COUNT, HTTPS_TARGETS_COUNT, PING_TARGETS_COUNT
            ),
        );
        self.emit_state(app);

        let app_clone = app.clone();
        let state_clone = self.clone();
        thread::spawn(move || {
            state_clone.run_benchmark_worker(
                &app_clone,
                effective_first_run,
                prev_strategy,
                prev_was_active,
                base_settings,
                engine_dir,
                is_elevated,
            );
        });

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_benchmark_worker(
        &self,
        app: &AppHandle,
        is_first_run: bool,
        prev_strategy: StrategyId,
        prev_was_active: bool,
        base_settings: Settings,
        engine_dir: PathBuf,
        is_elevated: bool,
    ) {
        let mut run_guard = BenchmarkRunGuard::new(self.clone(), app.clone());
        let started = Instant::now();
        let strategies = all_strategies();
        let total_strategies = strategies.len();
        let mut results: Vec<StrategyTestResult> = Vec::with_capacity(total_strategies);
        let mut fatal_error: Option<String> = None;

        // Предстартовая проверка прав и целостности комплекта winws2
        if cfg!(windows) && !is_elevated {
            fatal_error = Some(
                "Для тестирования стратегий ALT требуются права администратора (UAC)".to_string(),
            );
        } else {
            let integrity = verify_engine_integrity(&engine_dir);
            {
                let mut st = self.inner.lock().expect("runtime lock poisoned");
                st.integrity = integrity.clone();
            }
            if !integrity.ok {
                let detail = integrity
                    .errors
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Нарушена целостность комплекта winws2".to_string());
                fatal_error = Some(format!("Тест заблокирован проверкой целостности: {detail}"));
            } else if base_settings.auto_pause_on_vpn {
                if let Some(vpn_name) = vpn::detect_active_vpn(base_settings.game_filter) {
                    fatal_error = Some(format!(
                        "Активен {vpn_name}. Отключите VPN на время подбора стратегии ALT, чтобы получить точный результат и избежать конфликта."
                    ));
                }
            }
        }

        let ipset_exclude = if fatal_error.is_none() {
            match config::ensure_vpn_exclude_ipset() {
                Ok(p) => Some(p),
                Err(e) => {
                    fatal_error = Some(format!(
                        "Не удалось подготовить файл исключений VPN ({}): {e}. Тест остановлен для безопасной совместимости с VPN.",
                        config::VPN_EXCLUDE_IPSET_FILENAME
                    ));
                    None
                }
            }
        } else {
            None
        };

        if fatal_error.is_none() {
            for (idx, strat) in strategies.iter().enumerate() {
                if self.benchmark_cancel.load(Ordering::SeqCst) {
                    break;
                }

                let step_num = idx + 1;
                let base_pct = ((idx * 100) / total_strategies).min(99) as u8;
                let _ = app.emit(
                    "nox://benchmark-progress",
                    &BenchmarkProgress {
                        running: true,
                        strategy_index: step_num,
                        strategy_total: total_strategies,
                        current_strategy_id: strat.id,
                        current_strategy_name: strat.name.to_string(),
                        phase: "starting_engine".to_string(),
                        target_completed: 0,
                        target_total: TOTAL_TARGETS_COUNT,
                        overall_percent: base_pct,
                        completed_results: results.clone(),
                    },
                );

                let mut test_settings = base_settings.clone();
                test_settings.strategy_id = strat.id;

                match self.spawn_benchmark_winws2(
                    &engine_dir,
                    &test_settings,
                    ipset_exclude.as_deref(),
                ) {
                    Ok((pid, bench_gen, recent_stderr)) => {
                        self.push_log(
                            app,
                            "core",
                            "core",
                            "тест ALT",
                            format!(
                                "[{step_num}/{total_strategies}] {} запущен (PID {pid}), проверка 16 целей…",
                                strat.name
                            ),
                        );

                        let completed_snapshot = results.clone();
                        let app_ref = app.clone();
                        let strat_id = strat.id;
                        let strat_name = strat.name.to_string();
                        let watch_vpn = base_settings.auto_pause_on_vpn;
                        let game_filter = base_settings.game_filter;

                        let (strat_result, mid_probe_vpn) = probe_strategy_with_vpn_monitor(
                            strat,
                            &self.benchmark_cancel,
                            watch_vpn,
                            move || vpn::detect_active_vpn(game_filter),
                            move |done_targets| {
                                let sub_units = idx * TOTAL_TARGETS_COUNT + done_targets;
                                let total_units = total_strategies * TOTAL_TARGETS_COUNT;
                                let pct = ((sub_units * 100) / total_units).min(99) as u8;
                                let _ = app_ref.emit(
                                    "nox://benchmark-progress",
                                    &BenchmarkProgress {
                                        running: true,
                                        strategy_index: step_num,
                                        strategy_total: total_strategies,
                                        current_strategy_id: strat_id,
                                        current_strategy_name: strat_name.clone(),
                                        phase: "probing".to_string(),
                                        target_completed: done_targets,
                                        target_total: TOTAL_TARGETS_COUNT,
                                        overall_percent: pct,
                                        completed_results: completed_snapshot.clone(),
                                    },
                                );
                            },
                        );

                        let mid_probe_exit = self.check_benchmark_child_exited(bench_gen);

                        // Останавливаем собственный тестовый winws2 перед следующим профилем;
                        // при неудачной остановке немедленно прерываем тест и не запускаем следующий процесс.
                        if let Err(stop_err) = self.stop_child_only() {
                            self.push_log(app, "core", "err", "тест ALT", stop_err.clone());
                            fatal_error = Some(stop_err);
                            break;
                        }

                        if let Some(vpn_name) = mid_probe_vpn {
                            fatal_error = Some(format!(
                                "Во время теста подключился {vpn_name} — подбор стратегии прерван, чтобы не мешать VPN."
                            ));
                            break;
                        }

                        if !self.benchmark_cancel.load(Ordering::SeqCst) {
                            if let Some(code) = mid_probe_exit {
                                let hint = recent_stderr
                                    .lock()
                                    .ok()
                                    .and_then(|l| l.last().cloned())
                                    .unwrap_or_default();
                                let code_str = code
                                    .map(|c| c.to_string())
                                    .unwrap_or_else(|| "неизвестно".to_string());
                                let err_msg = if hint.is_empty() {
                                    format!("winws2 завершился во время проверки (код {code_str})")
                                } else {
                                    format!(
                                        "winws2 завершился во время проверки (код {code_str}): {hint}"
                                    )
                                };
                                self.push_log(
                                    app,
                                    "core",
                                    "err",
                                    "тест ALT",
                                    format!("{}: {err_msg}", strat.name),
                                );
                                results
                                    .push(benchmark::failed_engine_strategy_result(strat, err_msg));
                            } else {
                                let ms_text = strat_result
                                    .avg_priority_http_ms
                                    .or(strat_result.avg_http_ms)
                                    .map(|m| format!("{m} мс"))
                                    .unwrap_or_else(|| "—".to_string());
                                self.push_log(
                                    app,
                                    "sys",
                                    if strat_result.http_ok_total > 0 {
                                        "ok"
                                    } else {
                                        "warn"
                                    },
                                    "тест ALT",
                                    format!(
                                        "{}: Discord {}/{}, YouTube {}/{}, остальные {}/{}, ping {}/{} ({ms_text})",
                                        strat.name,
                                        strat_result.discord_ok,
                                        strat_result.discord_total,
                                        strat_result.youtube_ok,
                                        strat_result.youtube_total,
                                        strat_result.other_http_ok,
                                        strat_result.other_http_total,
                                        strat_result.ping_ok_total,
                                        strat_result.ping_total,
                                    ),
                                );
                                results.push(strat_result);
                            }
                        }
                    }
                    Err(err_msg) => {
                        if let Err(stop_err) = self.stop_child_only() {
                            self.push_log(app, "core", "err", "тест ALT", stop_err.clone());
                            fatal_error = Some(stop_err);
                            break;
                        }
                        if !self.benchmark_cancel.load(Ordering::SeqCst) {
                            self.push_log(
                                app,
                                "core",
                                "err",
                                "тест ALT",
                                format!("{}: не удалось запустить winws2 — {err_msg}", strat.name),
                            );
                            results.push(benchmark::failed_engine_strategy_result(strat, err_msg));
                        }
                    }
                }

                // Короткая пауза между перезапусками драйвера WinDivert
                for _ in 0..4 {
                    if self.benchmark_cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }

        // Гарантированно останавливаем собственный тестовый процесс winws2
        if let Err(stop_err) = self.stop_child_only() {
            self.push_log(app, "core", "err", "тест ALT", stop_err.clone());
            if fatal_error.is_none() {
                fatal_error = Some(stop_err);
            }
        }

        let cancelled = self.benchmark_cancel.load(Ordering::SeqCst);
        let all_tested = fatal_error.is_none() && results.len() == total_strategies;
        let winner_id = if all_tested {
            benchmark::rank_and_select_winner(&mut results, cancelled)
        } else {
            let _ = benchmark::rank_and_select_winner(&mut results, true);
            None
        };

        let post_action =
            decide_benchmark_post_action(is_first_run, winner_id, prev_strategy, prev_was_active);

        let _ = app.emit(
            "nox://benchmark-progress",
            &BenchmarkProgress {
                running: true,
                strategy_index: total_strategies,
                strategy_total: total_strategies,
                current_strategy_id: post_action.target_strategy_after_run,
                current_strategy_name: post_action
                    .target_strategy_after_run
                    .display_name()
                    .to_string(),
                phase: "restoring".to_string(),
                target_completed: TOTAL_TARGETS_COUNT,
                target_total: TOTAL_TARGETS_COUNT,
                overall_percent: 100,
                completed_results: results.clone(),
            },
        );

        let mut applied = false;
        let mut saved_winner = false;
        let mut paused_by_vpn = false;
        let mut restored_previous = false;
        let mut final_winner_id = winner_id;

        {
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");

            if post_action.auto_apply_winner {
                let best_id = post_action.target_strategy_after_run;
                match self.persist_settings(|st| {
                    let mut next = st.settings.clone();
                    next.strategy_id = best_id;
                    if post_action.persist_first_run_completion {
                        next.initial_benchmark_completed = true;
                        next.onboarding_completed_version = Some(APP_VERSION.to_string());
                    }
                    Ok((next, ()))
                }) {
                    Ok(_) => {
                        saved_winner = true;
                    }
                    Err(e) => {
                        self.push_log(
                            app,
                            "sys",
                            "err",
                            "конфиг",
                            format!("Не удалось сохранить выбранную стратегию: {e}"),
                        );
                        if fatal_error.is_none() {
                            fatal_error =
                                Some(format!("Не удалось сохранить выбранную стратегию: {e}"));
                        }
                        let mut st = self.inner.lock().expect("runtime lock poisoned");
                        st.settings.strategy_id = best_id;
                        if post_action.persist_first_run_completion {
                            st.settings.initial_benchmark_completed = true;
                            st.settings.onboarding_completed_version =
                                Some(APP_VERSION.to_string());
                        }
                    }
                }

                match self.start_engine_inner(app) {
                    Ok(snap) => {
                        paused_by_vpn = snap.status == EngineStatus::Paused;
                        applied = saved_winner && snap.status == EngineStatus::Active;
                        let log_msg = if applied {
                            format!(
                                "Лучшая стратегия {} сохранена и применена",
                                best_id.display_name()
                            )
                        } else if paused_by_vpn && saved_winner {
                            format!(
                                "Лучшая стратегия {} сохранена, но движок на паузе из-за активного VPN",
                                best_id.display_name()
                            )
                        } else if paused_by_vpn {
                            format!(
                                "Лучшая стратегия {} выбрана, но не сохранена на диск; движок на паузе (VPN)",
                                best_id.display_name()
                            )
                        } else {
                            format!(
                                "Лучшая стратегия {} выбрана, но не удалось подтвердить сохранение или запуск",
                                best_id.display_name()
                            )
                        };
                        self.push_log(
                            app,
                            "sys",
                            if applied { "ok" } else { "warn" },
                            "тест ALT",
                            log_msg,
                        );
                    }
                    Err(e) => {
                        self.push_log(
                            app,
                            "core",
                            "err",
                            "тест ALT",
                            format!(
                                "Не удалось применить {}: {e}. Восстанавливаем прежний профиль {}",
                                best_id.display_name(),
                                prev_strategy.display_name()
                            ),
                        );
                        final_winner_id = None;
                        saved_winner = false;
                        let restore_saved = self
                            .persist_settings(|st| {
                                let mut next = st.settings.clone();
                                next.strategy_id = prev_strategy;
                                Ok((next, ()))
                            })
                            .is_ok();
                        if !restore_saved {
                            let mut st = self.inner.lock().expect("runtime lock poisoned");
                            st.settings.strategy_id = prev_strategy;
                        }
                        let restore_engine_ok = if prev_was_active {
                            self.start_engine_inner(app).is_ok()
                        } else {
                            self.stop_engine_inner(app).is_ok()
                        };
                        restored_previous = restore_saved && restore_engine_ok;
                        if !restored_previous {
                            self.push_log(
                                app,
                                "core",
                                "err",
                                "тест ALT",
                                format!(
                                    "Не удалось полностью восстановить прежний профиль {}",
                                    prev_strategy.display_name()
                                ),
                            );
                        }
                    }
                }
            } else {
                let mut restore_saved = true;
                if post_action.persist_first_run_completion {
                    if let Err(e) = self.persist_settings(|st| {
                        let mut next = st.settings.clone();
                        next.strategy_id = prev_strategy;
                        next.initial_benchmark_completed = true;
                        next.onboarding_completed_version = Some(APP_VERSION.to_string());
                        Ok((next, ()))
                    }) {
                        restore_saved = false;
                        self.push_log(
                            app,
                            "sys",
                            "err",
                            "конфиг",
                            format!("Не удалось сохранить восстановленный профиль: {e}"),
                        );
                        let mut st = self.inner.lock().expect("runtime lock poisoned");
                        st.settings.strategy_id = prev_strategy;
                        st.settings.initial_benchmark_completed = true;
                        st.settings.onboarding_completed_version = Some(APP_VERSION.to_string());
                    }
                } else {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.settings.strategy_id = prev_strategy;
                }

                // Не запускаем движок против намерения пользователя или если во время теста подключился VPN.
                let restore_engine_ok = if post_action.should_start_engine {
                    match self.start_engine_inner(app) {
                        Ok(snap) => {
                            paused_by_vpn = snap.status == EngineStatus::Paused;
                            true
                        }
                        Err(e) => {
                            self.push_log(
                                app,
                                "core",
                                "err",
                                "тест ALT",
                                format!(
                                    "Не удалось перезапустить профиль {}: {e}",
                                    prev_strategy.display_name()
                                ),
                            );
                            false
                        }
                    }
                } else {
                    match self.stop_engine_inner(app) {
                        Ok(_) => true,
                        Err(e) => {
                            self.push_log(
                                app,
                                "core",
                                "err",
                                "тест ALT",
                                format!("Не удалось остановить движок после теста: {e}"),
                            );
                            false
                        }
                    }
                };
                restored_previous =
                    post_action.restore_previous && restore_saved && restore_engine_ok;

                if let Some(best_id) = final_winner_id {
                    let active_note = if !restored_previous {
                        " (ошибка восстановления)"
                    } else if paused_by_vpn {
                        " (на паузе из-за VPN)"
                    } else if post_action.should_start_engine {
                        " (обход снова запущен)"
                    } else {
                        ""
                    };
                    self.push_log(
                        app,
                        "sys",
                        if restored_previous { "ok" } else { "warn" },
                        "тест ALT",
                        format!(
                            "Рекомендована стратегия {} (по HTTPS); восстановлен прежний профиль {}{active_note}",
                            best_id.display_name(),
                            prev_strategy.display_name()
                        ),
                    );
                } else {
                    let reason = if cancelled {
                        format!(
                            "Тест отменён; восстановление профиля {}: {}",
                            prev_strategy.display_name(),
                            if restored_previous {
                                "OK"
                            } else {
                                "ошибка"
                            }
                        )
                    } else if let Some(ref err) = fatal_error {
                        err.clone()
                    } else {
                        format!(
                            "Успешных HTTPS-проверок не получено — победитель не выбран, сохранён профиль {}",
                            prev_strategy.display_name()
                        )
                    };

                    self.push_log(app, "sys", "warn", "тест ALT", reason);
                }
            }

            let report = BenchmarkReport {
                finished_at_ms: now_epoch_ms(),
                duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                cancelled,
                error: fatal_error,
                winner_id: final_winner_id,
                winner_name: final_winner_id.map(|id| id.display_name().to_string()),
                applied,
                saved_winner,
                paused_by_vpn,
                restored_previous,
                previous_strategy_id: prev_strategy,
                previous_was_active: prev_was_active,
                total_targets_per_strategy: TOTAL_TARGETS_COUNT,
                https_targets_per_strategy: HTTPS_TARGETS_COUNT,
                ping_targets_per_strategy: PING_TARGETS_COUNT,
                results,
            };

            {
                let mut st = self.inner.lock().expect("runtime lock poisoned");
                st.benchmark_running = false;
                st.last_benchmark_report = Some(report.clone());
            }
            run_guard.disarm();
            drop(_op);

            // Отправляем обновлённое состояние и отчёт после освобождения блокировок
            self.emit_state(app);
            let _ = app.emit("nox://benchmark-finished", &report);
        }
    }

    fn spawn_benchmark_winws2(
        &self,
        engine_dir: &Path,
        test_settings: &Settings,
        ipset_exclude: Option<&Path>,
    ) -> Result<BenchmarkSpawnInfo, String> {
        self.stop_child_only()?;

        let winws2_exe = engine_dir.join("winws2.exe");
        let args = build_winws2_args_with_exclude(engine_dir, test_settings, ipset_exclude);

        let mut cmd = Command::new(&winws2_exe);
        cmd.current_dir(engine_dir)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Не удалось запустить winws2.exe: {e}"))?;

        let pid = child.id();
        let job = match attach_child_to_job(&child) {
            Ok(j) => Some(j),
            Err(job_err) => {
                let kill_note =
                    match terminate_child_with_timeout(&mut child, Duration::from_secs(2)) {
                        Ok(()) => String::new(),
                        Err(k_err) => format!("; завершение дочернего процесса: {k_err}"),
                    };
                return Err(format!(
                    "Не удалось привязать winws2 к Windows Job Object: {job_err}{kill_note}"
                ));
            }
        };
        let stopping = Arc::new(AtomicBool::new(false));
        let recent_stderr: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        if let Some(stderr) = child.stderr.take() {
            let err_buf = Arc::clone(&recent_stderr);
            thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = String::from_utf8_lossy(&line).trim().to_string();
                            if !text.is_empty() {
                                if let Ok(mut list) = err_buf.lock() {
                                    if list.len() >= 8 {
                                        list.remove(0);
                                    }
                                    list.push(text);
                                }
                            }
                        }
                    }
                }
            });
        }

        let generation = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.generation += 1;
            st.generation
        };

        {
            let mut slot = self.process.lock().expect("process lock poisoned");
            *slot = Some(OwnedProcess {
                child,
                pid,
                generation,
                stopping,
                _job: job,
            });
        }

        // Ждём ~650 мс: убеждаемся, что winws2 не упал на старте и фильтры WinDivert инициализировались
        for _ in 0..13 {
            if self.benchmark_cancel.load(Ordering::SeqCst) {
                let _ = self.stop_child_only();
                return Err("Тестирование отменено".to_string());
            }
            thread::sleep(Duration::from_millis(50));

            let early_exit = {
                let mut slot = self.process.lock().expect("process lock poisoned");
                match slot.as_mut() {
                    Some(proc_ref) if proc_ref.generation == generation => {
                        match proc_ref.child.try_wait() {
                            Ok(Some(status)) => {
                                *slot = None;
                                Some(status.code())
                            }
                            Ok(None) | Err(_) => None,
                        }
                    }
                    _ => return Err("Тестовый запуск winws2 прерван".to_string()),
                }
            };

            if let Some(code) = early_exit {
                thread::sleep(Duration::from_millis(40));
                let hint = recent_stderr
                    .lock()
                    .ok()
                    .and_then(|l| l.last().cloned())
                    .unwrap_or_default();
                let code_str = code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "неизвестно".to_string());
                return Err(if hint.is_empty() {
                    format!("winws2 завершился на старте (код {code_str})")
                } else {
                    format!("winws2 завершился (код {code_str}): {hint}")
                });
            }
        }

        Ok((pid, generation, recent_stderr))
    }

    /// Фоновая проверка наличия более нового стабильного релиза на GitHub.
    pub fn check_updates_background(&self, app: &AppHandle) {
        if let Ok(Some(info)) = updater::check_latest_release(APP_VERSION) {
            {
                let mut st = self.inner.lock().expect("runtime lock poisoned");
                st.available_update = Some(info.clone());
            }
            self.push_log(
                app,
                "sys",
                "ok",
                "релиз",
                format!(
                    "Доступна новая стабильная версия Nox v{} (текущая v{})",
                    info.latest_version, info.current_version
                ),
            );
            let _ = app.emit("nox://update-available", &info);
            // Показываем окно, если Nox был свёрнут в трей, чтобы пользователь увидел обновление
            tray::show_main_window(app);
        }
    }

    /// Скачивает официальный установщик найденного обновления, проверяет SHA-256 и
    /// аттестацию GitHub Build Provenance, затем запускает его.
    /// Серверная блокировка `update_in_progress` исключает параллельный запуск двух установщиков.
    pub fn install_available_update(&self, app: &AppHandle) -> Result<(), String> {
        let _update_guard = UpdateInProgressGuard::acquire(&self.update_in_progress)?;
        let info = self
            .available_update()
            .ok_or_else(|| "Информация о новом релизе не найдена".to_string())?;

        self.push_log(
            app,
            "sys",
            "sys",
            "обновление",
            format!(
                "Скачивание Nox v{}, проверка SHA-256 и аттестации GitHub…",
                info.latest_version
            ),
        );

        let installer_path = match updater::download_and_launch_installer(&info) {
            Ok(p) => p,
            Err(err) => {
                self.push_log(app, "sys", "err", "обновление", err.clone());
                return Err(err);
            }
        };

        self.push_log(
            app,
            "sys",
            "ok",
            "обновление",
            format!(
                "SHA-256 и аттестация подтверждены, запущен {} — закрываем Nox для обновления",
                installer_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("установщик")
            ),
        );

        if let Err(err) = self.shutdown_sync() {
            self.push_log(app, "core", "warn", "обновление", err);
        }
        Ok(())
    }
}

/// Выполняет проверку стратегии с фоновым наблюдателем VPN, который прерывает замер
/// сразу при подключении VPN (не дожидаясь завершения всех 16 целей).
fn probe_strategy_with_vpn_monitor<F, D>(
    strategy: &StrategyInfo,
    external_cancel: &AtomicBool,
    watch_vpn: bool,
    mut detect_vpn: D,
    on_target_done: F,
) -> (StrategyTestResult, Option<String>)
where
    F: Fn(usize) + Sync,
    D: FnMut() -> Option<String> + Send,
{
    let local_cancel = Arc::new(AtomicBool::new(external_cancel.load(Ordering::SeqCst)));
    let watcher_done = Arc::new(AtomicBool::new(false));
    let detected_vpn: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let result = thread::scope(|scope| {
        let local_cancel_w = Arc::clone(&local_cancel);
        let watcher_done_w = Arc::clone(&watcher_done);
        let detected_vpn_w = Arc::clone(&detected_vpn);

        let watcher = scope.spawn(move || {
            while !watcher_done_w.load(Ordering::SeqCst) {
                if external_cancel.load(Ordering::SeqCst) {
                    local_cancel_w.store(true, Ordering::SeqCst);
                    break;
                }
                if watch_vpn {
                    if let Some(name) = detect_vpn() {
                        *detected_vpn_w.lock().unwrap_or_else(|p| p.into_inner()) = Some(name);
                        local_cancel_w.store(true, Ordering::SeqCst);
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(100));
            }
        });

        let res =
            benchmark::probe_all_targets_for_strategy(strategy, &local_cancel, on_target_done);
        watcher_done.store(true, Ordering::SeqCst);
        let _ = watcher.join();
        res
    });

    let vpn_hit = detected_vpn
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    (result, vpn_hit)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_intro_id_prefers_install_file_and_falls_back_to_version() {
        assert_eq!(
            effective_intro_install_id(Some("20261224-abc"), "0.2.1"),
            "20261224-abc"
        );
        assert_eq!(effective_intro_install_id(None, "0.2.1"), "version:0.2.1");
        assert_eq!(
            effective_intro_install_id(Some(""), "0.2.1"),
            "version:0.2.1"
        );
    }

    #[test]
    fn intro_shows_once_per_install_including_same_version_reinstall() {
        // Первая установка 0.2.1 -> показываем заставку
        let install_1 = effective_intro_install_id(Some("inst-021-a"), "0.2.1");
        assert!(compute_should_show_intro(false, None, &install_1));

        // Повторный запуск той же установки -> не показываем
        assert!(!compute_should_show_intro(
            false,
            Some("inst-021-a"),
            &install_1
        ));

        // Переустановка 0.2.1 поверх 0.2.1 (Inno создал новый nox-install.id) -> показываем снова!
        let install_2 = effective_intro_install_id(Some("inst-021-b"), "0.2.1");
        assert!(compute_should_show_intro(
            false,
            Some("inst-021-a"),
            &install_2
        ));

        // После показа в текущей сессии -> больше не показываем
        assert!(!compute_should_show_intro(
            true,
            Some("inst-021-a"),
            &install_2
        ));

        // Обновление с 0.2.0 (где intro_shown_install_id ещё не было) -> показываем
        assert!(compute_should_show_intro(false, None, &install_2));
    }

    #[test]
    fn initial_benchmark_runs_only_on_clean_launch_never_on_update_or_reinstall() {
        // Чистый запуск без settings.json и без завершённого теста -> автотест запускается
        assert!(compute_should_run_initial_benchmark(
            false, false, false, None
        ));

        // Уже обработан в текущей сессии -> не запускается повторно
        assert!(!compute_should_run_initial_benchmark(
            true, false, false, None
        ));

        // Обновление с 0.1.0 (settings.json существовал на диске, но onboarding_completed_version == None)
        // -> автотест НЕ запускается поверх сохранённого выбора!
        assert!(!compute_should_run_initial_benchmark(
            false, true, false, None
        ));

        // Обновление с 0.2.0 -> автотест НЕ запускается
        assert!(!compute_should_run_initial_benchmark(
            false,
            true,
            false,
            Some("0.2.0")
        ));

        // Переустановка 0.2.1 поверх 0.2.1 -> автотест НЕ запускается
        assert!(!compute_should_run_initial_benchmark(
            false,
            true,
            true,
            Some("0.2.1")
        ));

        // Даже если settings.json пересоздан, но флаг initial_benchmark_completed выставлен -> не запускается
        assert!(!compute_should_run_initial_benchmark(
            false, false, true, None
        ));
    }

    #[test]
    fn reinstall_triggers_intro_separately_from_saved_benchmark_completion() {
        let settings = Settings {
            strategy_id: StrategyId::Alt4,
            onboarding_completed_version: Some("0.2.0".to_string()),
            intro_shown_install_id: Some("inst-old".to_string()),
            initial_benchmark_completed: true,
            ..Settings::default()
        };

        let new_install_id = effective_intro_install_id(Some("inst-new"), "0.2.1");

        // Заставка должна показаться, а автотест — нет
        assert!(compute_should_show_intro(
            false,
            settings.intro_shown_install_id.as_deref(),
            &new_install_id
        ));
        assert!(!compute_should_run_initial_benchmark(
            false,
            true,
            settings.initial_benchmark_completed,
            settings.onboarding_completed_version.as_deref()
        ));
    }

    #[test]
    fn engine_affecting_flags_update_settings_and_reject_unknown() {
        assert!(setting_flag_affects_engine("game_filter"));
        assert!(setting_flag_affects_engine("use_youtube_hostlist"));
        assert!(!setting_flag_affects_engine("discord_voice_flowseal"));
        assert!(!setting_flag_affects_engine("auto_connect"));
        assert!(!setting_flag_affects_engine("minimize_to_tray"));
        assert!(!setting_flag_affects_engine("start_minimized"));

        let mut settings = Settings::default();
        assert!(!settings.game_filter);
        assert!(settings.use_youtube_hostlist);

        let game_label = apply_setting_flag(&mut settings, "game_filter", true)
            .expect("game_filter should apply");
        assert_eq!(game_label, "Обход VPN (WireGuard)");
        assert!(settings.game_filter);

        apply_setting_flag(&mut settings, "use_youtube_hostlist", false)
            .expect("use_youtube_hostlist should turn off");
        assert!(!settings.use_youtube_hostlist);

        assert!(apply_setting_flag(&mut settings, "discord_voice_flowseal", true).is_err());
        assert!(apply_setting_flag(&mut settings, "unknown_flag", true).is_err());
    }

    #[test]
    fn manual_retest_restores_previous_strategy_and_activity_while_recommending_winner() {
        // Пользователь был на ALT 4 с активным обходом; по HTTPS победил ALT 5
        let active_retest =
            decide_benchmark_post_action(false, Some(StrategyId::Alt5), StrategyId::Alt4, true);
        assert_eq!(
            active_retest,
            BenchmarkPostAction {
                auto_apply_winner: false,
                restore_previous: true,
                persist_first_run_completion: false,
                target_strategy_after_run: StrategyId::Alt4,
                should_start_engine: true,
            }
        );

        // Пользователь был на ALT 4 в остановленном состоянии; по HTTPS победил ALT 5
        let idle_retest =
            decide_benchmark_post_action(false, Some(StrategyId::Alt5), StrategyId::Alt4, false);
        assert_eq!(
            idle_retest,
            BenchmarkPostAction {
                auto_apply_winner: false,
                restore_previous: true,
                persist_first_run_completion: false,
                target_strategy_after_run: StrategyId::Alt4,
                should_start_engine: false,
            }
        );

        // Отменённый или неудачный ручной тест также восстанавливает ALT 4 и прежнюю активность
        let cancelled_retest = decide_benchmark_post_action(false, None, StrategyId::Alt4, true);
        assert_eq!(
            cancelled_retest,
            BenchmarkPostAction {
                auto_apply_winner: false,
                restore_previous: true,
                persist_first_run_completion: false,
                target_strategy_after_run: StrategyId::Alt4,
                should_start_engine: true,
            }
        );
    }

    #[test]
    fn clean_first_launch_auto_applies_winner_and_marks_completion() {
        assert!(is_clean_first_run_benchmark_allowed(
            true, false, false, None
        ));

        let first_run_win =
            decide_benchmark_post_action(true, Some(StrategyId::Alt3), StrategyId::Preset2, false);
        assert_eq!(
            first_run_win,
            BenchmarkPostAction {
                auto_apply_winner: true,
                restore_previous: false,
                persist_first_run_completion: true,
                target_strategy_after_run: StrategyId::Alt3,
                should_start_engine: true,
            }
        );

        let first_run_cancelled =
            decide_benchmark_post_action(true, None, StrategyId::Preset2, false);
        assert_eq!(
            first_run_cancelled,
            BenchmarkPostAction {
                auto_apply_winner: false,
                restore_previous: true,
                persist_first_run_completion: true,
                target_strategy_after_run: StrategyId::Preset2,
                should_start_engine: false,
            }
        );
    }

    #[test]
    fn upgrade_preserves_working_alt4_extended_settings_and_blocks_first_run_auto_apply() {
        let settings = Settings {
            strategy_id: StrategyId::Alt4,
            driver_mode: DriverMode::Extended,
            game_filter: true,
            use_youtube_hostlist: false,
            onboarding_completed_version: Some("0.2.1".to_string()),
            intro_shown_install_id: Some("inst-021".to_string()),
            initial_benchmark_completed: true,
            ..Settings::default()
        };

        let new_install_id = effective_intro_install_id(Some("inst-022"), "0.2.2");

        // Заставка для 0.2.2 покажется, но автотест и автоприменение заблокированы
        assert!(compute_should_show_intro(
            false,
            settings.intro_shown_install_id.as_deref(),
            &new_install_id
        ));
        assert!(!compute_should_run_initial_benchmark(
            false,
            true,
            settings.initial_benchmark_completed,
            settings.onboarding_completed_version.as_deref()
        ));
        assert!(!is_clean_first_run_benchmark_allowed(
            true,
            true,
            settings.initial_benchmark_completed,
            settings.onboarding_completed_version.as_deref()
        ));
        // Даже без флага initial_benchmark_completed наличие settings.json на диске защищает настройки
        assert!(!is_clean_first_run_benchmark_allowed(
            true, false, true, None
        ));
        assert!(!is_clean_first_run_benchmark_allowed(
            true, true, false, None
        ));

        // Проверка сохранения рабочих параметров пользователя
        assert_eq!(settings.strategy_id, StrategyId::Alt4);
        assert_eq!(settings.driver_mode, DriverMode::Extended);
        assert!(settings.game_filter);
        assert!(!settings.use_youtube_hostlist);
    }

    #[test]
    fn auto_pause_on_vpn_setting_updates_without_requiring_engine_flag_restart() {
        assert!(!setting_flag_affects_engine("auto_pause_on_vpn"));
        let mut settings = Settings::default();
        assert!(settings.auto_pause_on_vpn);

        let label = apply_setting_flag(&mut settings, "auto_pause_on_vpn", false)
            .expect("auto_pause_on_vpn should apply");
        assert_eq!(label, "Совместимость с VPN");
        assert!(!settings.auto_pause_on_vpn);

        apply_setting_flag(&mut settings, "auto_pause_on_vpn", true)
            .expect("auto_pause_on_vpn should turn on");
        assert!(settings.auto_pause_on_vpn);
    }

    #[test]
    fn terminate_child_with_timeout_stops_running_process() {
        #[cfg(windows)]
        let mut child = Command::new(benchmark::system32_exe("ping.exe"))
            .args(["-n", "10", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping");

        #[cfg(not(windows))]
        let mut child = Command::new("sleep")
            .arg("10")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleep");

        terminate_child_with_timeout(&mut child, Duration::from_secs(3))
            .expect("child should terminate cleanly");
        assert!(child.try_wait().expect("try_wait").is_some());
    }

    #[test]
    fn benchmark_args_include_vpn_ipset_exclude() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let exclude = PathBuf::from(r"C:\Users\Test\AppData\Local\Nox\ipset-exclude.txt");
        let args = build_winws2_args_with_exclude(&dir, &Settings::default(), Some(&exclude));
        assert!(
            args.iter()
                .any(|a| a.starts_with("--ipset-exclude=") && a.contains("ipset-exclude.txt")),
            "expected --ipset-exclude in args: {args:?}"
        );
    }

    #[test]
    fn update_in_progress_guard_rejects_parallel_updates() {
        let flag = Arc::new(AtomicBool::new(false));
        let first = UpdateInProgressGuard::acquire(&flag).expect("first update acquires lock");
        assert!(
            UpdateInProgressGuard::acquire(&flag).is_err(),
            "parallel update must be rejected"
        );
        drop(first);
        let second = UpdateInProgressGuard::acquire(&flag).expect("lock released on drop");
        drop(second);
    }

    #[test]
    fn stop_child_only_retains_process_on_timeout_until_reaped() {
        let state = AppState {
            inner: Arc::new(Mutex::new(RuntimeState {
                status: EngineStatus::Active,
                pid: None,
                started_at_ms: None,
                last_error: None,
                last_exit_code: None,
                is_elevated: false,
                autostart_enabled: false,
                settings: Settings::default(),
                engine_dir: PathBuf::from("engine"),
                integrity: IntegrityReport {
                    ok: true,
                    source: "test".to_string(),
                    checked_files: 0,
                    engine_dir: "engine".to_string(),
                    bundle_commit: BUNDLE_COMMIT.to_string(),
                    errors: vec![],
                },
                generation: 1,
                benchmark_running: false,
                effective_install_id: "test".to_string(),
                has_saved_settings_on_boot: false,
                intro_handled_in_session: true,
                initial_benchmark_handled_in_session: true,
                last_benchmark_report: None,
                available_update: None,
                desired_active: true,
                active_vpn_name: None,
            })),
            process: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(LogStore::new())),
            benchmark_cancel: Arc::new(AtomicBool::new(false)),
            update_in_progress: Arc::new(AtomicBool::new(false)),
            engine_op_lock: Arc::new(Mutex::new(())),
            settings_persist_lock: Arc::new(Mutex::new(())),
        };

        #[cfg(windows)]
        let child = Command::new(benchmark::system32_exe("ping.exe"))
            .args(["-n", "10", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping");
        #[cfg(not(windows))]
        let child = Command::new("sleep")
            .arg("10")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleep");

        let pid = child.id();
        {
            let mut slot = state.process.lock().expect("lock");
            *slot = Some(OwnedProcess {
                child,
                pid,
                generation: 1,
                stopping: Arc::new(AtomicBool::new(false)),
                _job: None,
            });
        }

        // При очень коротком таймауте дочерний процесс НЕ теряется, а остаётся в слоте.
        let res = state.stop_child_only_with_timeout(Duration::from_millis(0));
        if res.is_err() {
            assert!(
                state.has_running_process(),
                "process slot must stay occupied when termination times out"
            );
        }
        // Повторная остановка с нормальным таймаутом чисто завершает процесс.
        let _ = state.stop_child_only_with_timeout(Duration::from_secs(3));
        assert!(!state.has_running_process());
    }

    #[test]
    fn vpn_monitor_detects_mid_probe_vpn_activation() {
        use std::sync::atomic::AtomicUsize;

        let calls = AtomicUsize::new(0);
        let cancel = AtomicBool::new(false);
        let strat = &all_strategies()[0];
        let (_res, vpn_hit) = probe_strategy_with_vpn_monitor(
            strat,
            &cancel,
            true,
            || {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n >= 1 {
                    Some("Happ".to_string())
                } else {
                    None
                }
            },
            |_| {},
        );
        assert_eq!(vpn_hit.as_deref(), Some("Happ"));
    }
}
