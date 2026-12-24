use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Local;
use tauri::{AppHandle, Emitter};

use crate::autostart;
use crate::config;
use crate::integrity::{resolve_engine_dir, verify_engine_integrity};
use crate::models::{
    DriverMode, EngineStatus, IntegrityReport, LogEntry, Settings, StateSnapshot, StrategyId,
};
use crate::strategies::{build_winws2_args, clean_win_path, BUNDLE_COMMIT};
use crate::tray;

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
        }
    }
}

/// Потокобезопасное состояние приложения Nox и менеджер дочернего процесса `winws2.exe`.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<RuntimeState>>,
    process: Arc<Mutex<Option<OwnedProcess>>>,
    logs: Arc<Mutex<LogStore>>,
}

impl AppState {
    pub fn initialize() -> Self {
        let (settings, cfg_warning) = config::load_settings();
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
            })),
            process: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(LogStore::new())),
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
        // Если уже работает наш процесс — предварительно остановим его чисто
        if self.has_running_process() {
            let _ = self.stop_engine(app);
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
                    format!("Перезапуск winws2 со стратегией {}", strategy_id.display_name()),
                );
                return self.start_engine(app);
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
                return self.start_engine(app);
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
            return self.start_engine(app);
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
        let was_active = {
            let mut st = self.inner.lock().expect("runtime lock poisoned");
            st.settings = Settings::default();
            matches!(st.status, EngineStatus::Active | EngineStatus::Connecting)
        };
        config::save_settings(&Settings::default())?;

        self.push_log(
            app,
            "sys",
            "warn",
            "сброс",
            "Параметры клиента возвращены к значениям по умолчанию (ALT · TCP + QUIC)",
        );

        if was_active {
            return self.start_engine(app);
        }

        self.emit_state(app);
        Ok(self.snapshot())
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
