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
    BenchmarkProgress, BenchmarkReport, DriverMode, EngineStatus, IntegrityReport, LogEntry,
    Settings, StateSnapshot, StrategyId, StrategyTestResult, UpdateInfo,
};
use crate::strategies::{all_strategies, build_winws2_args, clean_win_path, BUNDLE_COMMIT};
use crate::tray;
use crate::updater;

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
fn attach_child_to_job(child: &Child) -> Option<JobHandle> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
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
            CloseHandle(job);
            return None;
        }

        let assigned = AssignProcessToJobObject(job, child.as_raw_handle());
        if assigned == 0 {
            CloseHandle(job);
            return None;
        }

        Some(JobHandle(job))
    }
}

#[cfg(not(windows))]
fn attach_child_to_job(_child: &Child) -> Option<JobHandle> {
    None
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
    launched_minimized: bool,
    first_launch_handled: bool,
    last_benchmark_report: Option<BenchmarkReport>,
    available_update: Option<UpdateInfo>,
}

/// Определяет, должен ли выполниться сценарий первого интерактивного запуска текущей версии.
/// При автозапуске или старте свёрнутым в трей тест никогда не запускается автоматически.
pub fn compute_first_launch_pending(
    launched_minimized: bool,
    first_launch_handled: bool,
    onboarding_completed_version: Option<&str>,
    current_version: &str,
) -> bool {
    !launched_minimized
        && !first_launch_handled
        && onboarding_completed_version != Some(current_version)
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

        let should_run_first_launch_flow = compute_first_launch_pending(
            self.launched_minimized,
            self.first_launch_handled,
            self.settings.onboarding_completed_version.as_deref(),
            APP_VERSION,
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
            should_run_first_launch_flow,
            has_benchmark_report: self.last_benchmark_report.is_some(),
        }
    }
}

/// Потокобезопасное состояние приложения Nox и менеджер дочернего процесса `winws2.exe`.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<RuntimeState>>,
    process: Arc<Mutex<Option<OwnedProcess>>>,
    logs: Arc<Mutex<LogStore>>,
    benchmark_cancel: Arc<AtomicBool>,
    engine_op_lock: Arc<Mutex<()>>,
}

impl AppState {
    pub fn initialize(launched_minimized_arg: bool) -> Self {
        let (settings, cfg_warning) = config::load_settings();
        let engine_dir = resolve_engine_dir().unwrap_or_else(|_| PathBuf::from("engine"));
        let integrity = verify_engine_integrity(&engine_dir);
        let is_elevated = is_process_elevated();
        let autostart_enabled = autostart::is_autostart_enabled();
        let hide_on_boot = launched_minimized_arg || settings.start_minimized;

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
                launched_minimized: hide_on_boot,
                first_launch_handled: false,
                last_benchmark_report: None,
                available_update: None,
            })),
            process: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(LogStore::new())),
            benchmark_cancel: Arc::new(AtomicBool::new(false)),
            engine_op_lock: Arc::new(Mutex::new(())),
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
        self.inner
            .lock()
            .expect("runtime lock poisoned")
            .snapshot()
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
        self.logs.lock().expect("logs lock poisoned").entries.clear();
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
            let _ = self.stop_engine_inner(app);
        }

        let (engine_dir, settings, is_elevated, generation) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.generation += 1;
            st.status = EngineStatus::Connecting;
            st.last_error = None;
            st.last_exit_code = None;
            (
                st.engine_dir.clone(),
                st.settings.clone(),
                st.is_elevated,
                st.generation,
            )
        };
        self.emit_state(app);

        if cfg!(windows) && !is_elevated {
            let msg = "Для запуска winws2 и драйвера WinDivert требуются права администратора (UAC)"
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

        let winws2_exe = engine_dir.join("winws2.exe");
        let args = build_winws2_args(&engine_dir, &settings);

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
        let job = attach_child_to_job(&child);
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
                let msg = format!("Процесс winws2 (PID {pid}) неожиданно завершился (код {code_str})");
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
        let stopped_pid = self.stop_child_only();

        {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.generation += 1;
            st.status = EngineStatus::Idle;
            st.pid = None;
            st.started_at_ms = None;
            st.last_error = None;
            st.last_exit_code = None;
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

    /// Тихая гарантированная остановка собственного процесса при завершении Nox.
    pub fn shutdown_sync(&self) {
        self.benchmark_cancel.store(true, Ordering::SeqCst);
        let _ = self.stop_child_only();
    }

    fn stop_child_only(&self) -> Option<u32> {
        let taken = {
            let mut slot = self.process.lock().expect("process lock poisoned");
            slot.take()
        };

        if let Some(mut proc_owned) = taken {
            proc_owned.stopping.store(true, Ordering::SeqCst);
            let pid = proc_owned.pid;
            let _ = proc_owned.child.kill();
            let _ = proc_owned.child.wait();
            // Drop `proc_owned` также закрывает Windows Job Object
            Some(pid)
        } else {
            None
        }
    }

    pub fn has_running_process(&self) -> bool {
        self.process
            .lock()
            .expect("process lock poisoned")
            .is_some()
    }

    pub fn select_strategy(
        &self,
        app: &AppHandle,
        strategy_id: StrategyId,
    ) -> Result<StateSnapshot, String> {
        self.ensure_not_benchmarking()?;
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        self.ensure_not_benchmarking()?;

        let (changed, was_active, settings) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            let changed = st.settings.strategy_id != strategy_id;
            st.settings.strategy_id = strategy_id;
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            (changed, active, st.settings.clone())
        };

        config::save_settings(&settings)?;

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

        let (changed, was_active, settings) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            let changed = st.settings.driver_mode != driver_mode;
            st.settings.driver_mode = driver_mode;
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            (changed, active, st.settings.clone())
        };

        config::save_settings(&settings)?;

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
        let affects_engine = matches!(flag_name, "game_filter" | "use_youtube_hostlist");
        if affects_engine {
            self.ensure_not_benchmarking()?;
        }
        let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
        if affects_engine {
            self.ensure_not_benchmarking()?;
        }

        let (restart_needed, label, settings) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            let mut restart = false;
            let label = match flag_name {
                "auto_connect" => {
                    st.settings.auto_connect = value;
                    "Автозапуск обхода при старте"
                }
                "minimize_to_tray" => {
                    st.settings.minimize_to_tray = value;
                    "Сворачивание в трей при закрытии"
                }
                "start_minimized" => {
                    st.settings.start_minimized = value;
                    "Запуск свёрнутым в трей"
                }
                "game_filter" => {
                    st.settings.game_filter = value;
                    restart = true;
                    "Фильтр Discord / STUN / WireGuard"
                }
                "use_youtube_hostlist" => {
                    st.settings.use_youtube_hostlist = value;
                    restart = true;
                    "Отдельный профиль YouTube (list-youtube.txt)"
                }
                _ => return Err(format!("Неизвестный параметр настройки: {flag_name}")),
            };
            let active = matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            (restart && active, label, st.settings.clone())
        };

        config::save_settings(&settings)?;

        self.push_log(
            app,
            "sys",
            "sys",
            "параметр",
            format!("{label}: {}", if value { "включено" } else { "выключено" }),
        );

        if restart_needed {
            return self.start_engine_inner(app);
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

        let (was_active, next_settings) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            let preserved_onboarding = st.settings.onboarding_completed_version.clone();
            let mut defaults = Settings::default();
            defaults.onboarding_completed_version = preserved_onboarding;
            st.settings = defaults.clone();
            (
                matches!(st.status, EngineStatus::Active | EngineStatus::Connecting),
                defaults,
            )
        };
        config::save_settings(&next_settings)?;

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

    /// Завершает сценарий первого запуска 0.2.0 при ручном пропуске пользователем.
    pub fn skip_first_launch_onboarding(&self, app: &AppHandle) -> Result<StateSnapshot, String> {
        let (settings, should_autoconnect) = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.first_launch_handled = true;
            st.settings.onboarding_completed_version = Some(APP_VERSION.to_string());
            let should_ac = st.settings.auto_connect
                && !st.benchmark_running
                && matches!(st.status, EngineStatus::Idle);
            (st.settings.clone(), should_ac)
        };

        config::save_settings(&settings)?;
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
        let (prev_strategy, prev_was_active, base_settings, engine_dir, is_elevated) = {
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            if st.benchmark_running {
                return Err("Тестирование стратегий ALT уже выполняется".to_string());
            }

            let prev_strategy = st.settings.strategy_id;
            let prev_was_active =
                matches!(st.status, EngineStatus::Active | EngineStatus::Connecting);
            let base_settings = st.settings.clone();
            let engine_dir = st.engine_dir.clone();
            let is_elevated = st.is_elevated;

            st.benchmark_running = true;
            if is_first_run {
                st.first_launch_handled = true;
            }
            st.generation += 1;
            st.status = EngineStatus::Idle;
            st.pid = None;
            st.started_at_ms = None;
            st.last_error = None;
            st.last_exit_code = None;
            self.benchmark_cancel.store(false, Ordering::SeqCst);
            drop(st);

            let _ = self.stop_child_only();
            (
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
                is_first_run,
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
                fatal_error = Some(format!(
                    "Тест заблокирован проверкой целостности: {detail}"
                ));
            }
        }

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

                match self.spawn_benchmark_winws2(&engine_dir, &test_settings) {
                    Ok(pid) => {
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

                        let strat_result = benchmark::probe_all_targets_for_strategy(
                            strat,
                            &self.benchmark_cancel,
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

                        // Останавливаем собственный тестовый winws2 перед следующим профилем
                        let _ = self.stop_child_only();

                        if !self.benchmark_cancel.load(Ordering::SeqCst) {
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
                    Err(err_msg) => {
                        let _ = self.stop_child_only();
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
        let _ = self.stop_child_only();

        let cancelled = self.benchmark_cancel.load(Ordering::SeqCst);
        let all_tested = fatal_error.is_none() && results.len() == total_strategies;
        let winner_id = if all_tested {
            benchmark::rank_and_select_winner(&mut results, cancelled)
        } else {
            let _ = benchmark::rank_and_select_winner(&mut results, true);
            None
        };

        let _ = app.emit(
            "nox://benchmark-progress",
            &BenchmarkProgress {
                running: true,
                strategy_index: total_strategies,
                strategy_total: total_strategies,
                current_strategy_id: winner_id.unwrap_or(prev_strategy),
                current_strategy_name: winner_id
                    .unwrap_or(prev_strategy)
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
        let mut restored_previous = false;
        let mut final_winner_id = winner_id;

        {
            let _op = self.engine_op_lock.lock().expect("engine op lock poisoned");

            if let Some(best_id) = winner_id {
                let settings_to_save = {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.benchmark_running = false;
                    st.settings.strategy_id = best_id;
                    if is_first_run {
                        st.settings.onboarding_completed_version = Some(APP_VERSION.to_string());
                    }
                    st.settings.clone()
                };

                if let Err(e) = config::save_settings(&settings_to_save) {
                    self.push_log(
                        app,
                        "sys",
                        "warn",
                        "конфиг",
                        format!("Не удалось сохранить выбранную стратегию: {e}"),
                    );
                }

                match self.start_engine_inner(app) {
                    Ok(_) => {
                        applied = true;
                        self.push_log(
                            app,
                            "sys",
                            "ok",
                            "тест ALT",
                            format!(
                                "Лучшая стратегия {} сохранена и применена",
                                best_id.display_name()
                            ),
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
                        restored_previous = true;
                        let fallback_settings = {
                            let mut st = self.inner.lock().expect("runtime lock poisoned");
                            st.settings.strategy_id = prev_strategy;
                            st.settings.clone()
                        };
                        let _ = config::save_settings(&fallback_settings);
                        if prev_was_active {
                            let _ = self.start_engine_inner(app);
                        } else {
                            let _ = self.stop_engine_inner(app);
                        }
                    }
                }
            } else {
                restored_previous = true;
                let restored_settings = {
                    let mut st = self.inner.lock().expect("runtime lock poisoned");
                    st.benchmark_running = false;
                    st.settings.strategy_id = prev_strategy;
                    if is_first_run {
                        st.settings.onboarding_completed_version = Some(APP_VERSION.to_string());
                    }
                    st.settings.clone()
                };

                if is_first_run {
                    let _ = config::save_settings(&restored_settings);
                }

                if prev_was_active {
                    let _ = self.start_engine_inner(app);
                } else {
                    let _ = self.stop_engine_inner(app);
                }

                let reason = if cancelled {
                    format!(
                        "Тест отменён; восстановлен прежний профиль {}",
                        prev_strategy.display_name()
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
            st.last_benchmark_report = Some(report.clone());
        }

        self.emit_state(app);
        let _ = app.emit("nox://benchmark-finished", &report);
    }

    fn spawn_benchmark_winws2(
        &self,
        engine_dir: &Path,
        test_settings: &Settings,
    ) -> Result<u32, String> {
        let _ = self.stop_child_only();

        let winws2_exe = engine_dir.join("winws2.exe");
        let args = build_winws2_args(engine_dir, test_settings);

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
        let job = attach_child_to_job(&child);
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

        Ok(pid)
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
        }
    }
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
    fn first_launch_flow_runs_only_on_first_interactive_launch_of_version() {
        assert!(compute_first_launch_pending(false, false, None, "0.2.0"));
        assert!(compute_first_launch_pending(
            false,
            false,
            Some("0.1.0"),
            "0.2.0"
        ));
        assert!(!compute_first_launch_pending(
            false,
            false,
            Some("0.2.0"),
            "0.2.0"
        ));
        assert!(!compute_first_launch_pending(false, true, None, "0.2.0"));
        // При автозапуске или запуске свёрнутым в трей тест не запускается
        assert!(!compute_first_launch_pending(true, false, None, "0.2.0"));
        assert!(!compute_first_launch_pending(
            true,
            false,
            Some("0.1.0"),
            "0.2.0"
        ));
    }
}
