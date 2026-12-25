use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::strategies::clean_win_path;

/// Префикс имени задачи автозагрузки в Планировщике заданий Windows (legacy + per-user).
pub const TASK_NAME: &str = "NoxAutostart";

/// Строит изолированное имя задачи автозагрузки для конкретного Windows-пользователя,
/// чтобы две учётные записи на одном ПК не перезаписывали настройки друг друга.
pub fn task_name_for_user(user_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(user_id.trim().to_lowercase().as_bytes());
    let digest = hasher.finalize();
    let suffix = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    format!("{TASK_NAME}-{suffix}")
}

/// Результат запроса к Планировщику заданий: строго различаем отсутствие задачи и ошибку.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskQueryState {
    Present,
    Missing,
    Error(String),
}

fn classify_task_query_result(exit_code: Option<i32>, detail: &str) -> TaskQueryState {
    if exit_code == Some(0) {
        return TaskQueryState::Present;
    }
    let lower = detail.to_lowercase();
    if lower.contains("не удается найти указанный файл")
        || lower.contains("не удаётся найти указанный файл")
        || lower.contains("the system cannot find the file specified")
        || lower.contains("cannot find the task")
        || lower.contains("указанная задача не существует")
    {
        return TaskQueryState::Missing;
    }
    if detail.trim().is_empty() {
        TaskQueryState::Error(format!("schtasks /Query завершился с кодом {exit_code:?}"))
    } else {
        TaskQueryState::Error(detail.trim().to_string())
    }
}

/// Проверяет, принадлежит ли XML существующей задачи указанному пользователю Windows.
fn xml_belongs_to_user(xml: &str, user_id: &str) -> bool {
    let needle = user_id.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let mut search = xml;
    while let Some(start) = search.find("<UserId>") {
        let rest = &search[start + "<UserId>".len()..];
        let Some(end) = rest.find("</UserId>") else {
            break;
        };
        let value = rest[..end]
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .trim()
            .to_lowercase();
        if value == needle {
            return true;
        }
        search = &rest[end + "</UserId>".len()..];
    }
    false
}

static TEMP_XML_COUNTER: AtomicU64 = AtomicU64::new(1);

const CP_OEM_CP866: u32 = 866;
const CP_UTF8: u32 = 65001;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetOEMCP() -> u32;
    fn MultiByteToWideChar(
        code_page: u32,
        dw_flags: u32,
        lp_multi_byte_str: *const u8,
        cb_multi_byte: i32,
        lp_wide_char_str: *mut u16,
        cch_wide_char: i32,
    ) -> i32;
}

const CP866_BOX_DRAWING: [char; 48] = [
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
    '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255D}', '\u{255C}', '\u{255B}', '\u{2510}',
    '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}', '\u{2500}', '\u{253C}', '\u{255E}', '\u{255F}',
    '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256C}', '\u{2567}',
    '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256B}',
    '\u{256A}', '\u{2518}', '\u{250C}', '\u{2588}', '\u{2584}', '\u{258C}', '\u{2590}', '\u{2580}',
];

const CP866_EXTENDED: [char; 16] = [
    '\u{0401}', '\u{0451}', '\u{0404}', '\u{0454}', '\u{0407}', '\u{0457}', '\u{040E}', '\u{045E}',
    '\u{00B0}', '\u{2219}', '\u{00B7}', '\u{221A}', '\u{2116}', '\u{00A4}', '\u{25A0}', '\u{00A0}',
];

/// Кодирует XML-строку в UTF-16LE с BOM (`0xFF 0xFE`), как требует `schtasks.exe /Create /XML`.
fn encode_utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len().saturating_mul(2));
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn decode_utf16_bytes(bytes: &[u8], little_endian: bool) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let unit = if little_endian {
            u16::from_le_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_be_bytes([chunk[0], chunk[1]])
        };
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

fn cp866_byte_to_char(byte: u8) -> char {
    match byte {
        0x00..=0x7F => byte as char,
        0x80..=0xAF => char::from_u32(0x0410 + u32::from(byte - 0x80)).unwrap_or('\u{FFFD}'),
        0xB0..=0xDF => CP866_BOX_DRAWING[(byte - 0xB0) as usize],
        0xE0..=0xEF => char::from_u32(0x0440 + u32::from(byte - 0xE0)).unwrap_or('\u{FFFD}'),
        0xF0..=0xFF => CP866_EXTENDED[(byte - 0xF0) as usize],
    }
}

fn decode_cp866(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(cp866_byte_to_char(byte));
    }
    out
}

#[cfg(windows)]
fn decode_with_win32_codepage(bytes: &[u8], code_page: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let input_len = i32::try_from(bytes.len()).ok()?;
    // SAFETY: `bytes` — валидный непустой буфер длиной `input_len <= i32::MAX`.
    // Передача null-указателя и нулевой длины запрашивает требуемый размер буфера UTF-16.
    let wide_len = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if wide_len <= 0 {
        return None;
    }

    let mut wide = vec![0u16; wide_len as usize];
    // SAFETY: `wide` имеет длину `wide_len`, совпадающую с размером, возвращённым Win32 выше.
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            wide.as_mut_ptr(),
            wide_len,
        )
    };
    if written <= 0 {
        return None;
    }

    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

fn active_oem_codepage() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: `GetOEMCP` не принимает аргументов и возвращает текущую OEM-кодировку системы.
        let cp = unsafe { GetOEMCP() };
        if cp != 0 {
            return cp;
        }
    }
    CP_UTF8
}

/// Декодирует вывод консольной утилиты Windows с учётом BOM, UTF-8 и системной OEM-кодировки.
fn decode_output_with_codepage(bytes: &[u8], oem_codepage: u32) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16_bytes(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16_bytes(rest, false);
    }
    if bytes.is_ascii() {
        return std::str::from_utf8(bytes)
            .map(str::to_owned)
            .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned());
    }
    if oem_codepage == CP_UTF8 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_owned();
    }

    #[cfg(windows)]
    if let Some(decoded) = decode_with_win32_codepage(bytes, oem_codepage) {
        return decoded;
    }

    if oem_codepage == CP_OEM_CP866 {
        return decode_cp866(bytes);
    }

    String::from_utf8_lossy(bytes).into_owned()
}

fn normalize_command_text(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_schtasks_detail_with_codepage(
    stdout: &[u8],
    stderr: &[u8],
    oem_codepage: u32,
) -> String {
    let err_text = normalize_command_text(&decode_output_with_codepage(stderr, oem_codepage));
    if !err_text.is_empty() {
        return err_text;
    }
    normalize_command_text(&decode_output_with_codepage(stdout, oem_codepage))
}

fn extract_schtasks_detail(out: &std::process::Output) -> String {
    extract_schtasks_detail_with_codepage(&out.stdout, &out.stderr, active_oem_codepage())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskAction {
    Create,
    Delete,
}

fn format_schtasks_error(action: TaskAction, exit_code: Option<i32>, detail: &str) -> String {
    let verb = match action {
        TaskAction::Create => "создать",
        TaskAction::Delete => "удалить",
    };
    let clean_detail = detail.trim();
    let lower = clean_detail.to_lowercase();
    let code_suffix = exit_code.map(|c| format!(" (код {c})")).unwrap_or_default();

    if lower.contains("отказано в доступе")
        || lower.contains("access is denied")
        || lower.contains("недостаточно прав")
        || lower.contains("требуются права")
        || lower.contains("elevation")
    {
        return format!(
            "Не удалось {verb} задачу автозагрузки {TASK_NAME}: недостаточно прав (отказано в доступе). Запустите Nox от имени администратора. Детали schtasks: {clean_detail}"
        );
    }

    if action == TaskAction::Create
        && (lower.contains("xml") || lower.contains("кодировк") || lower.contains("encoding"))
    {
        return format!(
            "Не удалось создать задачу автозагрузки {TASK_NAME}: Планировщик заданий отклонил XML задачи{code_suffix}. Детали schtasks: {clean_detail}"
        );
    }

    if lower.contains("служба планировщика")
        || lower.contains("task scheduler service")
        || lower.contains("сервер rpc недоступен")
        || lower.contains("rpc server is unavailable")
    {
        return format!(
            "Не удалось {verb} задачу автозагрузки {TASK_NAME}: служба Планировщика заданий Windows недоступна{code_suffix}. Детали schtasks: {clean_detail}"
        );
    }

    if clean_detail.is_empty() {
        return format!(
            "Не удалось {verb} задачу автозагрузки {TASK_NAME}{code_suffix}: schtasks.exe не вернул подробностей. Убедитесь, что Nox запущен от имени администратора."
        );
    }

    format!("Не удалось {verb} задачу автозагрузки {TASK_NAME}{code_suffix}: {clean_detail}")
}

/// RAII-охранник временного XML-файла задачи: гарантированно удаляет файл при выходе из области видимости.
struct TempXmlGuard {
    path: PathBuf,
}

impl TempXmlGuard {
    fn create_in(protected_dir: &Path, xml: &str) -> Result<Self, String> {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let encoded = encode_utf16le_with_bom(xml);

        for attempt in 0..16u32 {
            let seq = TEMP_XML_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate =
                protected_dir.join(format!(".nox-autostart-{pid}-{nanos}-{seq}-{attempt}.xml"));

            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut file) => {
                    let guard = Self { path: candidate };
                    let write_res = file.write_all(&encoded).and_then(|()| file.sync_all());
                    drop(file);
                    write_res
                        .map_err(|e| format!("Не удалось записать XML задачи автозагрузки: {e}"))?;
                    return Ok(guard);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    return Err(format!(
                        "Нет прав на запись в каталог установки {} для создания временного XML задачи автозагрузки. Запустите Nox от имени администратора.",
                        protected_dir.display()
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "Не удалось создать временный XML в защищённом каталоге {}: {e}",
                        protected_dir.display()
                    ));
                }
            }
        }

        Err(
            "Не удалось сгенерировать уникальное имя временного XML для задачи автозагрузки"
                .to_string(),
        )
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempXmlGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn schtasks_exe() -> PathBuf {
    if let Some(root) = std::env::var("SYSTEMROOT")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return PathBuf::from(root).join("System32").join("schtasks.exe");
    }
    PathBuf::from(r"C:\Windows\System32\schtasks.exe")
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_windows_user_id(
    domain: Option<&str>,
    computer: Option<&str>,
    username: Option<&str>,
) -> Option<String> {
    let user = username.map(str::trim).filter(|v| !v.is_empty())?;
    if user.contains('\\') || user.contains('@') {
        return Some(user.to_string());
    }
    let scope = domain
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| computer.map(str::trim).filter(|v| !v.is_empty()));
    match scope {
        Some(prefix) => Some(format!("{prefix}\\{user}")),
        None => Some(user.to_string()),
    }
}

fn current_windows_user_id() -> Option<String> {
    let domain = std::env::var("USERDOMAIN").ok();
    let computer = std::env::var("COMPUTERNAME").ok();
    let username = std::env::var("USERNAME").ok();
    format_windows_user_id(domain.as_deref(), computer.as_deref(), username.as_deref())
}

/// Строит XML-определение задачи Планировщика заданий Windows для свёрнутого автозапуска
/// от имени указанного пользователя (`DOMAIN\User` или `User`).
pub fn build_task_xml(exe_path: &Path, work_dir: &Path, user_id: &str) -> String {
    let cmd = xml_escape(&clean_win_path(exe_path));
    let dir = xml_escape(&clean_win_path(work_dir));
    let escaped_user = Some(user_id.trim())
        .filter(|u| !u.is_empty())
        .map(xml_escape);

    let trigger_user_line = match &escaped_user {
        Some(user) => format!("\r\n      <UserId>{user}</UserId>"),
        None => String::new(),
    };
    let principal_user_line = match &escaped_user {
        Some(user) => format!("\r\n      <UserId>{user}</UserId>"),
        None => String::new(),
    };

    format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n",
            "<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n",
            "  <RegistrationInfo>\r\n",
            "    <Author>Nox</Author>\r\n",
            "    <Description>Автозагрузка клиента Nox (zapret2) свёрнутым в системный трей при входе в Windows</Description>\r\n",
            "  </RegistrationInfo>\r\n",
            "  <Triggers>\r\n",
            "    <LogonTrigger>\r\n",
            "      <Enabled>true</Enabled>{trigger_user_line}\r\n",
            "    </LogonTrigger>\r\n",
            "  </Triggers>\r\n",
            "  <Principals>\r\n",
            "    <Principal id=\"Author\">{principal_user_line}\r\n",
            "      <LogonType>InteractiveToken</LogonType>\r\n",
            "      <RunLevel>HighestAvailable</RunLevel>\r\n",
            "    </Principal>\r\n",
            "  </Principals>\r\n",
            "  <Settings>\r\n",
            "    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n",
            "    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n",
            "    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n",
            "    <AllowHardTerminate>true</AllowHardTerminate>\r\n",
            "    <StartWhenAvailable>false</StartWhenAvailable>\r\n",
            "    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\r\n",
            "    <IdleSettings>\r\n",
            "      <StopOnIdleEnd>false</StopOnIdleEnd>\r\n",
            "      <RestartOnIdle>false</RestartOnIdle>\r\n",
            "    </IdleSettings>\r\n",
            "    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n",
            "    <Enabled>true</Enabled>\r\n",
            "    <Hidden>false</Hidden>\r\n",
            "    <RunOnlyIfIdle>false</RunOnlyIfIdle>\r\n",
            "    <WakeToRun>false</WakeToRun>\r\n",
            "    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n",
            "    <Priority>7</Priority>\r\n",
            "  </Settings>\r\n",
            "  <Actions Context=\"Author\">\r\n",
            "    <Exec>\r\n",
            "      <Command>{cmd}</Command>\r\n",
            "      <Arguments>--minimized</Arguments>\r\n",
            "      <WorkingDirectory>{dir}</WorkingDirectory>\r\n",
            "    </Exec>\r\n",
            "  </Actions>\r\n",
            "</Task>\r\n",
        ),
        trigger_user_line = trigger_user_line,
        principal_user_line = principal_user_line,
        cmd = cmd,
        dir = dir,
    )
}

fn run_schtasks(args: &[&str]) -> Result<std::process::Output, String> {
    let exe = schtasks_exe();
    let mut cmd = Command::new(&exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.output()
        .map_err(|e| format!("Не удалось запустить schtasks.exe ({}): {e}", exe.display()))
}

fn query_task_state(task_name: &str) -> TaskQueryState {
    match run_schtasks(&["/Query", "/TN", task_name]) {
        Ok(out) => {
            let detail = extract_schtasks_detail(&out);
            classify_task_query_result(out.status.code(), &detail)
        }
        Err(e) => TaskQueryState::Error(e),
    }
}

fn query_task_xml(task_name: &str) -> Result<Option<String>, String> {
    let out = run_schtasks(&["/Query", "/TN", task_name, "/XML"])?;
    let detail = extract_schtasks_detail(&out);
    match classify_task_query_result(out.status.code(), &detail) {
        TaskQueryState::Present => Ok(Some(decode_schtasks_bytes(&out.stdout))),
        TaskQueryState::Missing => Ok(None),
        TaskQueryState::Error(e) => Err(e),
    }
}

fn decode_schtasks_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        decode_utf16_bytes(&bytes[2..], true)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        decode_utf16_bytes(&bytes[2..], false)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Проверяет наличие задачи автозагрузки текущего пользователя (или legacy `NoxAutostart`,
/// только если её владелец совпадает с текущим пользователем).
pub fn is_autostart_enabled() -> bool {
    if !cfg!(windows) {
        return false;
    }
    let Some(user_id) = current_windows_user_id() else {
        return false;
    };
    let user_task = task_name_for_user(&user_id);
    if matches!(query_task_state(&user_task), TaskQueryState::Present) {
        return true;
    }
    if let Ok(Some(xml)) = query_task_xml(TASK_NAME) {
        return xml_belongs_to_user(&xml, &user_id);
    }
    false
}

/// Включает или отключает автозагрузку через Планировщик заданий Windows.
/// Задача привязана к конкретному пользователю (`NoxAutostart-<hash>`).
/// Legacy-задача `NoxAutostart` изменяется/удаляется только после проверки владельца.
pub fn set_autostart(enabled: bool, consent_confirmed: bool) -> Result<bool, String> {
    if enabled && !consent_confirmed {
        return Err(
            "Для включения автозагрузки требуется явное подтверждение пользователя".to_string(),
        );
    }

    if !cfg!(windows) {
        return Err("Планировщик заданий доступен только в Windows".to_string());
    }

    let user_id = current_windows_user_id().ok_or_else(|| {
        "Не удалось определить текущего пользователя Windows для настройки задачи автозагрузки"
            .to_string()
    })?;
    let user_task = task_name_for_user(&user_id);

    if !enabled {
        // Удаляем собственную per-user задачу, различая «не существует» и реальную ошибку.
        match query_task_state(&user_task) {
            TaskQueryState::Present => {
                let out = run_schtasks(&["/Delete", "/TN", &user_task, "/F"])?;
                match query_task_state(&user_task) {
                    TaskQueryState::Missing => {}
                    TaskQueryState::Present => {
                        let detail = extract_schtasks_detail(&out);
                        return Err(format_schtasks_error(
                            TaskAction::Delete,
                            out.status.code(),
                            &detail,
                        ));
                    }
                    TaskQueryState::Error(e) => {
                        return Err(format!(
                            "Не удалось проверить удаление задачи {user_task}: {e}"
                        ));
                    }
                }
            }
            TaskQueryState::Missing => {}
            TaskQueryState::Error(e) => {
                return Err(format!(
                    "Не удалось опросить задачу автозагрузки {user_task}: {e}"
                ));
            }
        }

        // Legacy-задачу удаляем ТОЛЬКО если она принадлежит текущему пользователю.
        if let Some(xml) = query_task_xml(TASK_NAME)? {
            if xml_belongs_to_user(&xml, &user_id) {
                let out = run_schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
                match query_task_state(TASK_NAME) {
                    TaskQueryState::Missing => {}
                    TaskQueryState::Present => {
                        let detail = extract_schtasks_detail(&out);
                        return Err(format_schtasks_error(
                            TaskAction::Delete,
                            out.status.code(),
                            &detail,
                        ));
                    }
                    TaskQueryState::Error(e) => {
                        return Err(format!(
                            "Не удалось проверить удаление legacy-задачи {TASK_NAME}: {e}"
                        ));
                    }
                }
            }
        }

        return Ok(false);
    }

    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к Nox.exe: {e}"))?;
    let canon_exe = fs::canonicalize(&exe_path).unwrap_or(exe_path);
    let work_dir = canon_exe
        .parent()
        .ok_or_else(|| "Не удалось определить рабочий каталог Nox.exe".to_string())?;

    let xml = build_task_xml(&canon_exe, work_dir, &user_id);

    // Временный XML создаётся исключительно в защищённом каталоге установки (Program Files\Nox)
    // в кодировке UTF-16LE с BOM и уникальным именем, а затем гарантированно удаляется через Drop.
    let temp_xml = TempXmlGuard::create_in(work_dir, &xml)?;
    let xml_arg = clean_win_path(temp_xml.path());
    let out = run_schtasks(&["/Create", "/TN", &user_task, "/XML", &xml_arg, "/F"])?;
    drop(temp_xml);

    if !out.status.success() {
        let detail = extract_schtasks_detail(&out);
        return Err(format_schtasks_error(
            TaskAction::Create,
            out.status.code(),
            &detail,
        ));
    }

    match query_task_state(&user_task) {
        TaskQueryState::Present => {}
        TaskQueryState::Missing => {
            return Err(format!(
                "Задача автозагрузки {user_task} не найдена в Планировщике заданий после создания"
            ));
        }
        TaskQueryState::Error(e) => {
            return Err(format!(
                "Не удалось подтвердить создание задачи автозагрузки {user_task}: {e}"
            ));
        }
    }

    // Если legacy-задача принадлежала ЭТОМУ же пользователю — убираем дубликат.
    if let Ok(Some(legacy_xml)) = query_task_xml(TASK_NAME) {
        if xml_belongs_to_user(&legacy_xml, &user_id) {
            let _ = run_schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]);
        }
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabling_autostart_without_consent_is_blocked() {
        let res = set_autostart(true, false);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("подтверждение"));
    }

    #[test]
    fn task_xml_uses_utf16_current_user_interactive_highest_and_escapes_paths() {
        let exe = Path::new(r"C:\Program Files\Nox & Test\Nox.exe");
        let dir = Path::new(r"C:\Program Files\Nox & Test");
        let xml = build_task_xml(exe, dir, r"DESKTOP-ПК\Иван & Ко");

        assert!(xml.starts_with(r#"<?xml version="1.0" encoding="UTF-16"?>"#));
        assert!(!xml.contains(r#"encoding="UTF-8""#));
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<UserId>DESKTOP-ПК\\Иван &amp; Ко</UserId>"));
        assert!(!xml.contains("Иван & Ко"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Arguments>--minimized</Arguments>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("Nox &amp; Test"));
        assert!(!xml.contains("Nox & Test"));

        // Проверяем порядок элементов XSD: в LogonTrigger <Enabled> перед <UserId>,
        // в Principal <UserId> перед <LogonType> и <RunLevel>.
        let trigger_start = xml.find("<LogonTrigger>").expect("LogonTrigger");
        let trigger_end = xml.find("</LogonTrigger>").expect("/LogonTrigger");
        let trigger_block = &xml[trigger_start..trigger_end];
        let enabled_pos = trigger_block
            .find("<Enabled>true</Enabled>")
            .expect("Enabled");
        let trigger_user_pos = trigger_block.find("<UserId>").expect("trigger UserId");
        assert!(enabled_pos < trigger_user_pos);

        let principal_start = xml.find("<Principal id=\"Author\">").expect("Principal");
        let principal_end = xml.find("</Principal>").expect("/Principal");
        let principal_block = &xml[principal_start..principal_end];
        let principal_user_pos = principal_block.find("<UserId>").expect("principal UserId");
        let logon_type_pos = principal_block
            .find("<LogonType>InteractiveToken</LogonType>")
            .expect("LogonType");
        let run_level_pos = principal_block
            .find("<RunLevel>HighestAvailable</RunLevel>")
            .expect("RunLevel");
        assert!(principal_user_pos < logon_type_pos);
        assert!(logon_type_pos < run_level_pos);
    }

    #[test]
    fn temp_xml_guard_writes_utf16le_bom_uses_unique_name_and_cleans_up_on_drop() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nox_autostart_guard_{nanos}"));
        fs::create_dir_all(&dir).expect("mkdir");

        let sample = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task>Автозагрузка Nox</Task>";
        let saved_path;
        {
            let guard_a = TempXmlGuard::create_in(&dir, sample).expect("create a");
            let guard_b = TempXmlGuard::create_in(&dir, sample).expect("create b");
            assert_ne!(guard_a.path(), guard_b.path());
            assert!(guard_a.path().is_file());

            let raw_bytes = fs::read(guard_a.path()).expect("read raw");
            assert!(raw_bytes.starts_with(&[0xFF, 0xFE]));
            assert_eq!((raw_bytes.len() - 2) % 2, 0);
            assert_eq!(decode_utf16_bytes(&raw_bytes[2..], true), sample);

            saved_path = guard_a.path().to_path_buf();
        }

        assert!(!saved_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf16le_bom_encoding_matches_xml_declaration_and_preserves_cyrillic() {
        let exe = Path::new(r"C:\Пользователи\Иван\Nox\Nox.exe");
        let dir = Path::new(r"C:\Пользователи\Иван\Nox");
        let xml = build_task_xml(exe, dir, r"DESKTOP-ПК\Иван");
        let bytes = encode_utf16le_with_bom(&xml);

        assert!(bytes.starts_with(&[0xFF, 0xFE]));
        assert_eq!(&bytes[2..8], &[b'<', 0x00, b'?', 0x00, b'x', 0x00]);

        let roundtrip = decode_output_with_codepage(&bytes, CP_OEM_CP866);
        assert_eq!(roundtrip, xml);
        assert!(roundtrip.contains("Автозагрузка клиента Nox"));
        assert!(roundtrip.contains(r"C:\Пользователи\Иван\Nox\Nox.exe"));
    }

    #[test]
    fn decodes_russian_oem_cp866_output_without_mojibake() {
        // "ОШИБКА: Отказано в доступе." в кодировке OEM CP866.
        let cp866_access_denied: &[u8] = &[
            0x8E, 0x98, 0x88, 0x81, 0x8A, 0x80, b':', b' ', 0x8E, 0xE2, 0xAA, 0xA0, 0xA7, 0xA0,
            0xAD, 0xAE, b' ', 0xA2, b' ', 0xA4, 0xAE, 0xE1, 0xE2, 0xE3, 0xAF, 0xA5, b'.',
        ];
        // "Ёж и ёж №1" в кодировке OEM CP866.
        let cp866_yo_and_numero: &[u8] =
            &[0xF0, 0xA6, b' ', 0xA8, b' ', 0xF1, 0xA6, b' ', 0xFC, b'1'];

        assert_eq!(
            decode_cp866(cp866_access_denied),
            "ОШИБКА: Отказано в доступе."
        );
        assert_eq!(
            decode_output_with_codepage(cp866_access_denied, CP_OEM_CP866),
            "ОШИБКА: Отказано в доступе."
        );
        assert_eq!(decode_cp866(cp866_yo_and_numero), "Ёж и ёж №1");
        assert_eq!(
            decode_output_with_codepage(cp866_yo_and_numero, CP_OEM_CP866),
            "Ёж и ёж №1"
        );
    }

    #[test]
    fn decodes_utf8_with_and_without_bom_and_utf16le_output() {
        let utf8_msg = "ОШИБКА: XML-файл задачи содержит некорректное значение.";
        assert_eq!(
            decode_output_with_codepage(utf8_msg.as_bytes(), CP_OEM_CP866),
            utf8_msg
        );
        assert_eq!(
            decode_output_with_codepage(utf8_msg.as_bytes(), CP_UTF8),
            utf8_msg
        );

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice("Успешно: задача создана.".as_bytes());
        assert_eq!(
            decode_output_with_codepage(&utf8_bom, CP_OEM_CP866),
            "Успешно: задача создана."
        );

        let utf16_bom = encode_utf16le_with_bom("Задача NoxAutostart");
        assert_eq!(
            decode_output_with_codepage(&utf16_bom, CP_OEM_CP866),
            "Задача NoxAutostart"
        );
        assert_eq!(decode_output_with_codepage(b"", CP_OEM_CP866), "");
        assert_eq!(
            decode_output_with_codepage(b"SUCCESS", CP_OEM_CP866),
            "SUCCESS"
        );
    }

    #[test]
    fn format_windows_user_id_handles_domain_computer_and_upn() {
        assert_eq!(
            format_windows_user_id(Some("DESKTOP-ПК"), Some("OTHER"), Some("Иван")),
            Some(r"DESKTOP-ПК\Иван".to_string())
        );
        assert_eq!(
            format_windows_user_id(None, Some("WORKSTATION"), Some("User")),
            Some(r"WORKSTATION\User".to_string())
        );
        assert_eq!(
            format_windows_user_id(Some(" "), Some(""), Some("SoloUser")),
            Some("SoloUser".to_string())
        );
        assert_eq!(
            format_windows_user_id(Some("DOM"), None, Some(r"CORP\alice")),
            Some(r"CORP\alice".to_string())
        );
        assert_eq!(
            format_windows_user_id(Some("DOM"), None, Some("alice@corp.local")),
            Some("alice@corp.local".to_string())
        );
        assert_eq!(
            format_windows_user_id(Some("DOM"), Some("PC"), Some("   ")),
            None
        );
    }

    #[test]
    fn formats_readable_russian_errors_from_cp866_schtasks_output() {
        let mut cp866_stderr = b"\r\n".to_vec();
        cp866_stderr.extend_from_slice(&[
            0x8E, 0x98, 0x88, 0x81, 0x8A, 0x80, b':', b' ', 0x8E, 0xE2, 0xAA, 0xA0, 0xA7, 0xA0,
            0xAD, 0xAE, b' ', 0xA2, b' ', 0xA4, 0xAE, 0xE1, 0xE2, 0xE3, 0xAF, 0xA5, b'.',
        ]);
        cp866_stderr.extend_from_slice(b"\r\n");

        let detail = extract_schtasks_detail_with_codepage(b"", &cp866_stderr, CP_OEM_CP866);
        assert_eq!(detail, "ОШИБКА: Отказано в доступе.");

        let access_err = format_schtasks_error(TaskAction::Create, Some(1), &detail);
        assert!(access_err.contains("недостаточно прав"));
        assert!(access_err.contains("от имени администратора"));
        assert!(access_err.contains("ОШИБКА: Отказано в доступе."));
        assert!(!access_err.contains('\u{FFFD}'));

        let xml_err = format_schtasks_error(
            TaskAction::Create,
            Some(1),
            "ОШИБКА: XML-файл задачи содержит ошибку (1,40):encoding",
        );
        assert!(xml_err.contains("отклонил XML задачи"));
        assert!(xml_err.contains("(1,40):encoding"));

        let empty_err = format_schtasks_error(TaskAction::Delete, Some(1), "");
        assert!(empty_err.contains("удалить"));
        assert!(empty_err.contains("(код 1)"));
        assert!(empty_err.contains("не вернул подробностей"));
    }

    #[test]
    fn isolates_autostart_task_names_per_windows_user() {
        let alice = task_name_for_user(r"PC\Alice");
        let alice_lower = task_name_for_user(r"pc\alice");
        let bob = task_name_for_user(r"PC\Bob");
        assert!(alice.starts_with("NoxAutostart-"));
        assert_eq!(alice, alice_lower);
        assert_ne!(alice, bob);
    }

    #[test]
    fn distinguishes_missing_task_from_real_scheduler_errors() {
        assert_eq!(
            classify_task_query_result(Some(0), ""),
            TaskQueryState::Present
        );
        assert_eq!(
            classify_task_query_result(
                Some(1),
                "ERROR: The system cannot find the file specified."
            ),
            TaskQueryState::Missing
        );
        assert_eq!(
            classify_task_query_result(Some(1), "ОШИБКА: Не удается найти указанный файл."),
            TaskQueryState::Missing
        );
        assert!(matches!(
            classify_task_query_result(Some(1), "ERROR: Access is denied."),
            TaskQueryState::Error(_)
        ));
        assert!(matches!(
            classify_task_query_result(Some(5), ""),
            TaskQueryState::Error(_)
        ));
    }

    #[test]
    fn checks_legacy_task_owner_before_touching_it() {
        let exe = Path::new(r"C:\Program Files\Nox\Nox.exe");
        let dir = Path::new(r"C:\Program Files\Nox");
        let xml = build_task_xml(exe, dir, r"DESKTOP-ПК\Иван & Ко");
        assert!(xml_belongs_to_user(&xml, r"DESKTOP-ПК\Иван & Ко"));
        assert!(xml_belongs_to_user(&xml, r"desktop-пк\иван & ко"));
        assert!(!xml_belongs_to_user(&xml, r"DESKTOP-ПК\Мария"));
    }
}
