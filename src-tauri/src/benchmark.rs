use std::cmp::Ordering;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::models::{
    StrategyId, StrategyInfo, StrategyTestResult, TargetCheckResult, TargetGroup, TargetKind,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Максимальное число одновременно проверяемых целей для одного профиля ALT.
pub const MAX_PROBE_CONCURRENCY: usize = 6;

const CURL_CONNECT_TIMEOUT_SECS: &str = "3";
const CURL_MAX_TIME_SECS: &str = "5";
const CURL_HARD_TIMEOUT: Duration = Duration::from_millis(6500);

#[cfg(windows)]
const PING_TIMEOUT_MS_STR: &str = "1500";
const PING_HARD_TIMEOUT: Duration = Duration::from_millis(3200);

const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// Описание одной фиксированной проверочной цели (перенесено из `targets-reference.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeTarget {
    pub key: &'static str,
    pub label: &'static str,
    pub group: TargetGroup,
    pub kind: TargetKind,
    pub url: Option<&'static str>,
    pub host: &'static str,
}

/// Фиксированный список из 16 целей:
/// - 12 HTTPS-целей (Discord: 4, YouTube: 4, Google: 2, Cloudflare: 2) — проверяются по HTTPS с проверкой TLS и ping;
/// - 4 публичных DNS-цели (Cloudflare DNS, Google DNS) — проверяются только ping.
pub const FIXED_TARGETS: [ProbeTarget; 16] = [
    // Discord (4)
    ProbeTarget {
        key: "DiscordMain",
        label: "Discord Web",
        group: TargetGroup::Discord,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://discord.com"),
        host: "discord.com",
    },
    ProbeTarget {
        key: "DiscordGateway",
        label: "Discord Gateway",
        group: TargetGroup::Discord,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://gateway.discord.gg"),
        host: "gateway.discord.gg",
    },
    ProbeTarget {
        key: "DiscordCDN",
        label: "Discord CDN",
        group: TargetGroup::Discord,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://cdn.discordapp.com"),
        host: "cdn.discordapp.com",
    },
    ProbeTarget {
        key: "DiscordUpdates",
        label: "Discord Updates",
        group: TargetGroup::Discord,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://updates.discord.com"),
        host: "updates.discord.com",
    },
    // YouTube (4)
    ProbeTarget {
        key: "YouTubeWeb",
        label: "YouTube Web",
        group: TargetGroup::Youtube,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://www.youtube.com"),
        host: "www.youtube.com",
    },
    ProbeTarget {
        key: "YouTubeShort",
        label: "YouTube Short",
        group: TargetGroup::Youtube,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://youtu.be"),
        host: "youtu.be",
    },
    ProbeTarget {
        key: "YouTubeImage",
        label: "YouTube Images",
        group: TargetGroup::Youtube,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://i.ytimg.com"),
        host: "i.ytimg.com",
    },
    ProbeTarget {
        key: "YouTubeVideoRedirect",
        label: "YouTube Video",
        group: TargetGroup::Youtube,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://redirector.googlevideo.com"),
        host: "redirector.googlevideo.com",
    },
    // Google (2)
    ProbeTarget {
        key: "GoogleMain",
        label: "Google Search",
        group: TargetGroup::Google,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://www.google.com"),
        host: "www.google.com",
    },
    ProbeTarget {
        key: "GoogleGstatic",
        label: "Google Static",
        group: TargetGroup::Google,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://www.gstatic.com"),
        host: "www.gstatic.com",
    },
    // Cloudflare (2)
    ProbeTarget {
        key: "CloudflareWeb",
        label: "Cloudflare Web",
        group: TargetGroup::Cloudflare,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://www.cloudflare.com"),
        host: "www.cloudflare.com",
    },
    ProbeTarget {
        key: "CloudflareCDN",
        label: "Cloudflare CDN",
        group: TargetGroup::Cloudflare,
        kind: TargetKind::HttpsAndPing,
        url: Some("https://cdnjs.cloudflare.com"),
        host: "cdnjs.cloudflare.com",
    },
    // Public DNS (PING-only, 4)
    ProbeTarget {
        key: "CloudflareDNS1111",
        label: "Cloudflare DNS 1.1.1.1",
        group: TargetGroup::Dns,
        kind: TargetKind::PingOnly,
        url: None,
        host: "1.1.1.1",
    },
    ProbeTarget {
        key: "CloudflareDNS1001",
        label: "Cloudflare DNS 1.0.0.1",
        group: TargetGroup::Dns,
        kind: TargetKind::PingOnly,
        url: None,
        host: "1.0.0.1",
    },
    ProbeTarget {
        key: "GoogleDNS8888",
        label: "Google DNS 8.8.8.8",
        group: TargetGroup::Dns,
        kind: TargetKind::PingOnly,
        url: None,
        host: "8.8.8.8",
    },
    ProbeTarget {
        key: "GoogleDNS8844",
        label: "Google DNS 8.8.4.4",
        group: TargetGroup::Dns,
        kind: TargetKind::PingOnly,
        url: None,
        host: "8.8.4.4",
    },
];

pub const TOTAL_TARGETS_COUNT: usize = FIXED_TARGETS.len();
pub const HTTPS_TARGETS_COUNT: usize = 12;
pub const PING_TARGETS_COUNT: usize = FIXED_TARGETS.len();

/// Результат выполнения системной утилиты с жёстким таймаутом.
#[derive(Debug)]
pub struct CommandRunOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed_ms: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandRunError {
    SpawnFailed(String),
    Timeout,
    Cancelled,
}

/// Абсолютный путь к системной утилите Windows в `%SYSTEMROOT%\System32` (без PATH и shell).
pub fn system32_exe(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var("SYSTEMROOT")
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            return PathBuf::from(root).join("System32").join(name);
        }
        PathBuf::from(r"C:\Windows\System32").join(name)
    }

    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin").join(name.trim_end_matches(".exe"))
    }
}

/// Запускает дочерний процесс напрямую (без shell, с `CREATE_NO_WINDOW`),
/// контролируя жёсткий таймаут и атомарный флаг отмены.
pub fn run_command_with_timeout(
    exe: &Path,
    args: &[&str],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<CommandRunOutput, CommandRunError> {
    if cancel.is_some_and(|c| c.load(AtomicOrdering::SeqCst)) {
        return Err(CommandRunError::Cancelled);
    }

    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| CommandRunError::SpawnFailed(format!("{}: {e}", exe.display())))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = started + timeout;
    let exit_code = loop {
        if cancel.is_some_and(|c| c.load(AtomicOrdering::SeqCst)) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(CommandRunError::Cancelled);
        }

        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_reader.join();
                    let _ = stderr_reader.join();
                    return Err(CommandRunError::Timeout);
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(CommandRunError::Timeout);
            }
        }
    };

    let elapsed_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();

    Ok(CommandRunOutput {
        exit_code,
        stdout,
        stderr,
        elapsed_ms,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct CurlProbeParsed {
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: Option<u32>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HttpStatusPolicy {
    /// Главные веб-страницы: успехом считаются только HTTP 2xx/3xx.
    MainWebPage,
    /// Корни вспомогательных CDN/Gateway: допускаются HTTP 2xx/3xx и ожидаемые
    /// 400/403/404/405/426 как подтверждение TLS-соединения, но не 429 и не 451.
    AuxiliaryEndpoint,
}

fn http_status_policy_for_target(target_key: &str) -> HttpStatusPolicy {
    match target_key {
        "DiscordMain" | "YouTubeWeb" | "YouTubeShort" | "GoogleMain" | "CloudflareWeb" => {
            HttpStatusPolicy::MainWebPage
        }
        _ => HttpStatusPolicy::AuxiliaryEndpoint,
    }
}

fn is_http_status_acceptable(policy: HttpStatusPolicy, http_code: u16) -> bool {
    if (200..=399).contains(&http_code) {
        return true;
    }
    match policy {
        HttpStatusPolicy::MainWebPage => false,
        HttpStatusPolicy::AuxiliaryEndpoint => matches!(http_code, 400 | 403 | 404 | 405 | 426),
    }
}

fn parse_curl_probe_output_with_policy(
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
    exit_code: Option<i32>,
    fallback_elapsed_ms: u32,
    policy: HttpStatusPolicy,
) -> CurlProbeParsed {
    let stdout = String::from_utf8_lossy(stdout_bytes);
    let trimmed = stdout.trim();
    let mut parts = trimmed.split_whitespace();

    let status_num = parts.next().and_then(|s| s.parse::<u16>().ok());
    let status = status_num.filter(|&c| c > 0);

    let parsed_ms = parts.next().and_then(|s| {
        let normalized = s.replace(',', ".");
        let secs = normalized.parse::<f64>().ok()?;
        if secs.is_finite() && secs >= 0.0 {
            let ms = (secs * 1000.0).round() as u32;
            Some(ms.max(1))
        } else {
            None
        }
    });

    let code = exit_code.unwrap_or(-1);
    if code == 0 {
        if let Some(http_code) = status {
            if is_http_status_acceptable(policy, http_code) {
                return CurlProbeParsed {
                    ok: true,
                    status: Some(http_code),
                    latency_ms: Some(parsed_ms.unwrap_or_else(|| fallback_elapsed_ms.max(1))),
                    error: None,
                };
            }
            return CurlProbeParsed {
                ok: false,
                status: Some(http_code),
                latency_ms: parsed_ms,
                error: Some(format!("HTTP {http_code}")),
            };
        }
    }

    let err_label = classify_curl_error(code, stderr_bytes);
    CurlProbeParsed {
        ok: false,
        status,
        latency_ms: None,
        error: Some(err_label),
    }
}

fn parse_curl_probe_output_for_target(
    target_key: &str,
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
    exit_code: Option<i32>,
    fallback_elapsed_ms: u32,
) -> CurlProbeParsed {
    parse_curl_probe_output_with_policy(
        stdout_bytes,
        stderr_bytes,
        exit_code,
        fallback_elapsed_ms,
        http_status_policy_for_target(target_key),
    )
}

/// Разбирает вывод `curl.exe -q ... -w "%{http_code}\t%{time_total}"`.
/// Учитывает локализованный разделитель дробной части (`.` и `,`).
pub fn parse_curl_probe_output(
    stdout_bytes: &[u8],
    stderr_bytes: &[u8],
    exit_code: Option<i32>,
    fallback_elapsed_ms: u32,
) -> CurlProbeParsed {
    parse_curl_probe_output_with_policy(
        stdout_bytes,
        stderr_bytes,
        exit_code,
        fallback_elapsed_ms,
        HttpStatusPolicy::AuxiliaryEndpoint,
    )
}

fn classify_curl_error(exit_code: i32, stderr_bytes: &[u8]) -> String {
    match exit_code {
        6 => "Ошибка DNS".to_string(),
        7 => "Нет соединения".to_string(),
        28 => "Таймаут HTTPS".to_string(),
        35 => "Ошибка TLS handshake".to_string(),
        51 | 60 | 77 => "Ошибка сертификата TLS".to_string(),
        52 => "Пустой ответ".to_string(),
        56 => "Сброс соединения".to_string(),
        _ => {
            let text = String::from_utf8_lossy(stderr_bytes);
            let lower = text.to_ascii_lowercase();
            if lower.contains("ssl") || lower.contains("tls") || lower.contains("schannel") || lower.contains("cert") {
                "Ошибка TLS".to_string()
            } else if lower.contains("timed out") || lower.contains("timeout") {
                "Таймаут HTTPS".to_string()
            } else if exit_code > 0 {
                format!("Ошибка curl ({exit_code})")
            } else {
                "Недоступно".to_string()
            }
        }
    }
}

/// Декодирует байты OEM-кодировки CP866 (стандартная консоль русской Windows) в UTF-8.
pub fn decode_cp866(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x00..=0x7F => b as char,
            0x80..=0xAF => char::from_u32(0x0410 + (b - 0x80) as u32).unwrap_or('?'),
            0xE0..=0xEF => char::from_u32(0x0440 + (b - 0xE0) as u32).unwrap_or('?'),
            0xF0 => 'Ё',
            0xF1 => 'ё',
            0xFF => ' ',
            _ => ' ',
        };
        out.push(ch);
    }
    out
}

/// Декодирует байты Windows-1251 (ANSI кириллица) в UTF-8.
pub fn decode_cp1251(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x00..=0x7F => b as char,
            0xA8 => 'Ё',
            0xB8 => 'ё',
            0xC0..=0xFF => char::from_u32(0x0410 + (b - 0xC0) as u32).unwrap_or('?'),
            _ => ' ',
        };
        out.push(ch);
    }
    out
}

/// Извлекает задержку ICMP ping в миллисекундах из вывода `ping.exe` (русский CP866/CP1251/UTF-8 и английский).
pub fn parse_ping_output(stdout_bytes: &[u8]) -> Option<u32> {
    if let Ok(utf8) = std::str::from_utf8(stdout_bytes) {
        if let Some(ms) = parse_ping_latency_from_text(utf8) {
            return Some(ms);
        }
    }

    let cp866 = decode_cp866(stdout_bytes);
    if let Some(ms) = parse_ping_latency_from_text(&cp866) {
        return Some(ms);
    }

    let cp1251 = decode_cp1251(stdout_bytes);
    parse_ping_latency_from_text(&cp1251)
}

pub fn parse_ping_latency_from_text(text: &str) -> Option<u32> {
    let mut reply_samples = Vec::new();
    let mut summary_sample = None;

    for line in text.lines() {
        let lower = line.to_lowercase();

        // Проверяем индивидуальные ответы: "время=14мс", "время<1мс", "time=14ms", "time<1ms"
        if let Some(ms) = extract_latency_after_keywords(&lower, &["время", "time"]) {
            reply_samples.push(ms);
            continue;
        }

        // Резервный разбор итоговой строки: "Среднее = 14 мсек", "Average = 14ms"
        if summary_sample.is_none() {
            if let Some(ms) = extract_latency_after_keywords(&lower, &["среднее", "average"]) {
                summary_sample = Some(ms);
            }
        }
    }

    if !reply_samples.is_empty() {
        let sum: u64 = reply_samples.iter().map(|&v| v as u64).sum();
        let avg = ((sum as f64) / (reply_samples.len() as f64)).round() as u32;
        return Some(avg.max(1));
    }

    summary_sample
}

fn extract_latency_after_keywords(line: &str, keywords: &[&str]) -> Option<u32> {
    for kw in keywords {
        let mut search_from = 0usize;
        while let Some(rel_pos) = line[search_from..].find(kw) {
            let start = search_from + rel_pos + kw.len();
            search_from = start;

            let rest = line[start..].trim_start();
            let (is_lt, after_op) = if let Some(s) = rest.strip_prefix('=') {
                (false, s)
            } else if let Some(s) = rest.strip_prefix('<') {
                (true, s)
            } else {
                continue;
            };

            let after_op = after_op.trim_start();
            let mut num_end = 0usize;
            for (i, ch) in after_op.char_indices() {
                if ch.is_ascii_digit() || ch == '.' || ch == ',' {
                    num_end = i + ch.len_utf8();
                } else {
                    break;
                }
            }
            if num_end == 0 {
                continue;
            }

            let num_str = &after_op[..num_end];
            let unit_rest = after_op[num_end..].trim_start();
            let valid_unit = unit_rest.starts_with("мсек")
                || unit_rest.starts_with("мс")
                || unit_rest.starts_with("ms");
            if !valid_unit {
                continue;
            }

            let normalized = num_str.replace(',', ".");
            if let Ok(val) = normalized.parse::<f64>() {
                if val.is_finite() && val >= 0.0 {
                    let ms = if is_lt {
                        1
                    } else {
                        (val.round() as u32).max(1)
                    };
                    return Some(ms);
                }
            }
        }
    }
    None
}

fn probe_https(target_key: &str, url: &str, cancel: &AtomicBool) -> CurlProbeParsed {
    let curl_exe = system32_exe("curl.exe");
    let null_dev = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let args = [
        "-q",
        "-s",
        "-S",
        "-o",
        null_dev,
        "--connect-timeout",
        CURL_CONNECT_TIMEOUT_SECS,
        "--max-time",
        CURL_MAX_TIME_SECS,
        "--tlsv1.2",
        "--proto",
        "=https",
        "-A",
        "Nox/0.2.0",
        "-w",
        "%{http_code}\t%{time_total}",
        url,
    ];

    match run_command_with_timeout(&curl_exe, &args, CURL_HARD_TIMEOUT, Some(cancel)) {
        Ok(out) => parse_curl_probe_output_for_target(
            target_key,
            &out.stdout,
            &out.stderr,
            out.exit_code,
            out.elapsed_ms,
        ),
        Err(CommandRunError::Timeout) => CurlProbeParsed {
            ok: false,
            status: None,
            latency_ms: None,
            error: Some("Таймаут HTTPS".to_string()),
        },
        Err(CommandRunError::Cancelled) => CurlProbeParsed {
            ok: false,
            status: None,
            latency_ms: None,
            error: Some("Отменено".to_string()),
        },
        Err(CommandRunError::SpawnFailed(e)) => CurlProbeParsed {
            ok: false,
            status: None,
            latency_ms: None,
            error: Some(format!("curl.exe: {e}")),
        },
    }
}

fn probe_ping(host: &str, cancel: &AtomicBool) -> (bool, Option<u32>, Option<String>) {
    let ping_exe = system32_exe("ping.exe");
    #[cfg(windows)]
    let args = ["-n", "1", "-w", PING_TIMEOUT_MS_STR, host];
    #[cfg(not(windows))]
    let args = ["-c", "1", "-W", "2", host];

    match run_command_with_timeout(&ping_exe, &args, PING_HARD_TIMEOUT, Some(cancel)) {
        Ok(out) => {
            if let Some(ms) = parse_ping_output(&out.stdout) {
                (true, Some(ms), None)
            } else {
                (false, None, Some("Нет ICMP-ответа".to_string()))
            }
        }
        Err(CommandRunError::Timeout) => (false, None, Some("Таймаут ICMP".to_string())),
        Err(CommandRunError::Cancelled) => (false, None, Some("Отменено".to_string())),
        Err(CommandRunError::SpawnFailed(e)) => (false, None, Some(format!("ping.exe: {e}"))),
    }
}

fn probe_single_target(target: ProbeTarget, cancel: &AtomicBool) -> TargetCheckResult {
    let (http_ok, http_status, http_ms, http_error) = match (target.kind, target.url) {
        (TargetKind::HttpsAndPing, Some(url)) => {
            let res = probe_https(target.key, url, cancel);
            (Some(res.ok), res.status, res.latency_ms, res.error)
        }
        _ => (None, None, None, None),
    };

    let (ping_ok, ping_ms, ping_error) = if cancel.load(AtomicOrdering::SeqCst) {
        (false, None, Some("Отменено".to_string()))
    } else {
        probe_ping(target.host, cancel)
    };

    TargetCheckResult {
        key: target.key.to_string(),
        label: target.label.to_string(),
        group: target.group,
        kind: target.kind,
        url: target.url.map(str::to_string),
        host: target.host.to_string(),
        http_ok,
        http_status,
        http_ms,
        http_error,
        ping_ok,
        ping_ms,
        ping_error,
    }
}

fn skipped_target_result(target: ProbeTarget, reason: &str) -> TargetCheckResult {
    TargetCheckResult {
        key: target.key.to_string(),
        label: target.label.to_string(),
        group: target.group,
        kind: target.kind,
        url: target.url.map(str::to_string),
        host: target.host.to_string(),
        http_ok: match target.kind {
            TargetKind::HttpsAndPing => Some(false),
            TargetKind::PingOnly => None,
        },
        http_status: None,
        http_ms: None,
        http_error: match target.kind {
            TargetKind::HttpsAndPing => Some(reason.to_string()),
            TargetKind::PingOnly => None,
        },
        ping_ok: false,
        ping_ms: None,
        ping_error: Some(reason.to_string()),
    }
}

/// Строит сводку для стратегии, когда `winws2.exe` не удалось запустить.
pub fn failed_engine_strategy_result(
    strategy: &StrategyInfo,
    engine_error: String,
) -> StrategyTestResult {
    let targets = FIXED_TARGETS
        .iter()
        .copied()
        .map(|t| skipped_target_result(t, "winws2 не запущен"))
        .collect();
    summarize_strategy_result(strategy, false, Some(engine_error), targets)
}

/// Проверяет все 16 фиксированных целей для уже запущенного профиля ALT
/// с ограниченным параллелизмом (`MAX_PROBE_CONCURRENCY`).
pub fn probe_all_targets_for_strategy<F>(
    strategy: &StrategyInfo,
    cancel: &AtomicBool,
    on_target_done: F,
) -> StrategyTestResult
where
    F: Fn(usize) + Sync,
{
    let queue: Mutex<VecDeque<(usize, ProbeTarget)>> =
        Mutex::new(FIXED_TARGETS.iter().copied().enumerate().collect());
    let slots: Mutex<Vec<Option<TargetCheckResult>>> = Mutex::new(vec![None; FIXED_TARGETS.len()]);
    let completed = AtomicUsize::new(0);

    thread::scope(|scope| {
        for _ in 0..MAX_PROBE_CONCURRENCY {
            scope.spawn(|| loop {
                if cancel.load(AtomicOrdering::SeqCst) {
                    break;
                }
                let next_item = {
                    let mut guard = queue.lock().expect("probe queue lock poisoned");
                    guard.pop_front()
                };
                let Some((idx, target)) = next_item else {
                    break;
                };
                if cancel.load(AtomicOrdering::SeqCst) {
                    break;
                }
                let result = probe_single_target(target, cancel);
                {
                    let mut guard = slots.lock().expect("probe slots lock poisoned");
                    guard[idx] = Some(result);
                }
                let done = completed.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                on_target_done(done);
            });
        }
    });

    let mut slots_vec = slots.into_inner().expect("probe slots lock poisoned");
    let targets = FIXED_TARGETS
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, target)| {
            slots_vec[idx]
                .take()
                .unwrap_or_else(|| skipped_target_result(target, "Отменено"))
        })
        .collect();

    summarize_strategy_result(strategy, true, None, targets)
}

/// Подсчитывает агрегированные показатели доступности и задержек по 16 целям.
/// Отсутствие ICMP ping НЕ считается недоступностью для HTTPS-целей.
pub fn summarize_strategy_result(
    strategy: &StrategyInfo,
    engine_started: bool,
    engine_error: Option<String>,
    targets: Vec<TargetCheckResult>,
) -> StrategyTestResult {
    let mut discord_ok = 0u8;
    let mut discord_total = 0u8;
    let mut youtube_ok = 0u8;
    let mut youtube_total = 0u8;
    let mut other_http_ok = 0u8;
    let mut other_http_total = 0u8;
    let mut http_ok_total = 0u8;
    let mut http_total = 0u8;
    let mut ping_ok_total = 0u8;
    let mut ping_total = 0u8;
    let mut dns_ping_ok = 0u8;
    let mut dns_ping_total = 0u8;

    let mut priority_http_ms = Vec::new();
    let mut all_http_ms = Vec::new();
    let mut all_ping_ms = Vec::new();

    for t in &targets {
        ping_total = ping_total.saturating_add(1);
        if t.ping_ok {
            ping_ok_total = ping_ok_total.saturating_add(1);
            if let Some(ms) = t.ping_ms {
                all_ping_ms.push(ms);
            }
        }

        if t.group == TargetGroup::Dns {
            dns_ping_total = dns_ping_total.saturating_add(1);
            if t.ping_ok {
                dns_ping_ok = dns_ping_ok.saturating_add(1);
            }
            continue;
        }

        if t.kind == TargetKind::HttpsAndPing {
            http_total = http_total.saturating_add(1);
            let ok = t.http_ok == Some(true);
            if ok {
                http_ok_total = http_ok_total.saturating_add(1);
                if let Some(ms) = t.http_ms {
                    all_http_ms.push(ms);
                    if matches!(t.group, TargetGroup::Discord | TargetGroup::Youtube) {
                        priority_http_ms.push(ms);
                    }
                }
            }

            match t.group {
                TargetGroup::Discord => {
                    discord_total = discord_total.saturating_add(1);
                    if ok {
                        discord_ok = discord_ok.saturating_add(1);
                    }
                }
                TargetGroup::Youtube => {
                    youtube_total = youtube_total.saturating_add(1);
                    if ok {
                        youtube_ok = youtube_ok.saturating_add(1);
                    }
                }
                TargetGroup::Google | TargetGroup::Cloudflare => {
                    other_http_total = other_http_total.saturating_add(1);
                    if ok {
                        other_http_ok = other_http_ok.saturating_add(1);
                    }
                }
                TargetGroup::Dns => {}
            }
        }
    }

    StrategyTestResult {
        strategy_id: strategy.id,
        strategy_name: strategy.name.to_string(),
        strategy_tag: strategy.tag.to_string(),
        engine_started,
        engine_error,
        discord_ok,
        discord_total,
        youtube_ok,
        youtube_total,
        other_http_ok,
        other_http_total,
        http_ok_total,
        http_total,
        ping_ok_total,
        ping_total,
        dns_ping_ok,
        dns_ping_total,
        avg_priority_http_ms: average_ms(&priority_http_ms),
        avg_http_ms: average_ms(&all_http_ms),
        avg_ping_ms: average_ms(&all_ping_ms),
        targets,
    }
}

fn average_ms(values: &[u32]) -> Option<u32> {
    if values.is_empty() {
        return None;
    }
    let sum: u64 = values.iter().map(|&v| v as u64).sum();
    Some(((sum as f64) / (values.len() as f64)).round() as u32)
}

fn strategy_order(id: StrategyId) -> usize {
    StrategyId::ALL
        .iter()
        .position(|&s| s == id)
        .unwrap_or(usize::MAX)
}

fn cmp_opt_ms_asc(a: Option<u32>, b: Option<u32>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Проверяет, может ли стратегия быть выбрана победителем:
/// требуется успешный запуск `winws2` и хотя бы одна успешная HTTPS-проверка
/// Discord или YouTube (доступность только Google/Cloudflare недостаточна).
pub fn is_eligible_winner(result: &StrategyTestResult) -> bool {
    result.engine_started && (result.discord_ok > 0 || result.youtube_ok > 0)
}

/// Компаратор ранжирования стратегий ALT от лучшей к худшей:
/// 1. Успешный запуск `winws2`
/// 2. Суммарная доступность Discord + YouTube (при равенстве приоритет профилю, где доступны оба сервиса)
/// 3. Доступность остальных HTTPS-сайтов (Google, Cloudflare)
/// 4. Минимальная средняя задержка HTTPS (Discord+YouTube, затем всех сайтов)
/// 5. Задержка и число ICMP-ответов (только как дополнительный критерий)
pub fn compare_strategy_results(a: &StrategyTestResult, b: &StrategyTestResult) -> Ordering {
    b.engine_started
        .cmp(&a.engine_started)
        .then_with(|| {
            let a_priority = a.discord_ok.saturating_add(a.youtube_ok);
            let b_priority = b.discord_ok.saturating_add(b.youtube_ok);
            b_priority.cmp(&a_priority)
        })
        .then_with(|| {
            let a_both = a.discord_ok > 0 && a.youtube_ok > 0;
            let b_both = b.discord_ok > 0 && b.youtube_ok > 0;
            b_both.cmp(&a_both)
        })
        .then_with(|| b.other_http_ok.cmp(&a.other_http_ok))
        .then_with(|| cmp_opt_ms_asc(a.avg_priority_http_ms, b.avg_priority_http_ms))
        .then_with(|| cmp_opt_ms_asc(a.avg_http_ms, b.avg_http_ms))
        .then_with(|| cmp_opt_ms_asc(a.avg_ping_ms, b.avg_ping_ms))
        .then_with(|| b.ping_ok_total.cmp(&a.ping_ok_total))
        .then_with(|| strategy_order(a.strategy_id).cmp(&strategy_order(b.strategy_id)))
}

/// Сортирует результаты и выбирает победителя, только если тест не был отменён
/// и есть хотя бы одна стратегия с успешной проверкой Discord или YouTube.
pub fn rank_and_select_winner(
    results: &mut [StrategyTestResult],
    cancelled: bool,
) -> Option<StrategyId> {
    results.sort_by(compare_strategy_results);
    if cancelled {
        return None;
    }
    results
        .first()
        .filter(|best| is_eligible_winner(best))
        .map(|best| best.strategy_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategies::all_strategies;
    use std::collections::HashSet;

    fn make_mock_result(
        id: StrategyId,
        engine_started: bool,
        discord_ok: u8,
        youtube_ok: u8,
        other_http_ok: u8,
        avg_priority_http_ms: Option<u32>,
        avg_http_ms: Option<u32>,
        ping_ok_total: u8,
        avg_ping_ms: Option<u32>,
    ) -> StrategyTestResult {
        StrategyTestResult {
            strategy_id: id,
            strategy_name: id.display_name().to_string(),
            strategy_tag: "test".to_string(),
            engine_started,
            engine_error: if engine_started {
                None
            } else {
                Some("start error".to_string())
            },
            discord_ok,
            discord_total: 4,
            youtube_ok,
            youtube_total: 4,
            other_http_ok,
            other_http_total: 4,
            http_ok_total: discord_ok + youtube_ok + other_http_ok,
            http_total: 12,
            ping_ok_total,
            ping_total: 16,
            dns_ping_ok: ping_ok_total.min(4),
            dns_ping_total: 4,
            avg_priority_http_ms,
            avg_http_ms,
            avg_ping_ms,
            targets: Vec::new(),
        }
    }

    #[test]
    fn fixed_targets_match_reference_counts_and_https_requirements() {
        assert_eq!(FIXED_TARGETS.len(), 16);

        let mut keys = HashSet::new();
        let mut https_count = 0usize;
        let mut discord_count = 0usize;
        let mut youtube_count = 0usize;
        let mut google_count = 0usize;
        let mut cloudflare_count = 0usize;
        let mut dns_count = 0usize;

        for t in FIXED_TARGETS {
            assert!(keys.insert(t.key), "duplicate target key: {}", t.key);
            assert!(!t.host.is_empty());
            match t.kind {
                TargetKind::HttpsAndPing => {
                    https_count += 1;
                    let url = t.url.expect("HTTPS target must have url");
                    assert!(url.starts_with("https://"), "non-HTTPS url: {url}");
                }
                TargetKind::PingOnly => {
                    assert!(t.url.is_none());
                    assert_eq!(t.group, TargetGroup::Dns);
                }
            }
            match t.group {
                TargetGroup::Discord => discord_count += 1,
                TargetGroup::Youtube => youtube_count += 1,
                TargetGroup::Google => google_count += 1,
                TargetGroup::Cloudflare => cloudflare_count += 1,
                TargetGroup::Dns => dns_count += 1,
            }
        }

        assert_eq!(https_count, 12);
        assert_eq!(discord_count, 4);
        assert_eq!(youtube_count, 4);
        assert_eq!(google_count, 2);
        assert_eq!(cloudflare_count, 2);
        assert_eq!(dns_count, 4);
    }

    #[test]
    fn parses_curl_output_with_dot_and_russian_comma_decimal() {
        let dot = parse_curl_probe_output(b"200\t0.245", b"", Some(0), 300);
        assert!(dot.ok);
        assert_eq!(dot.status, Some(200));
        assert_eq!(dot.latency_ms, Some(245));

        let comma = parse_curl_probe_output(b"404\t0,183", b"", Some(0), 210);
        assert!(comma.ok);
        assert_eq!(comma.status, Some(404));
        assert_eq!(comma.latency_ms, Some(183));

        let tls_fail = parse_curl_probe_output(b"000\t0.040", b"schannel error", Some(35), 40);
        assert!(!tls_fail.ok);
        assert_eq!(tls_fail.status, None);
        assert_eq!(tls_fail.error.as_deref(), Some("Ошибка TLS handshake"));

        let timeout = parse_curl_probe_output(b"000\t3.001", b"", Some(28), 3001);
        assert!(!timeout.ok);
        assert_eq!(timeout.error.as_deref(), Some("Таймаут HTTPS"));

        let server_err = parse_curl_probe_output(b"503\t0.120", b"", Some(0), 120);
        assert!(!server_err.ok);
        assert_eq!(server_err.status, Some(503));
    }

    #[test]
    fn parses_english_and_russian_ping_including_cp866() {
        let en = b"Reply from 1.1.1.1: bytes=32 time=14ms TTL=57\r\n";
        assert_eq!(parse_ping_output(en), Some(14));

        let en_lt = b"Reply from 127.0.0.1: bytes=32 time<1ms TTL=128\r\n";
        assert_eq!(parse_ping_output(en_lt), Some(1));

        let ru_utf8 = "Ответ от 1.1.1.1: число байт=32 время=27мс TTL=57\r\n".as_bytes();
        assert_eq!(parse_ping_output(ru_utf8), Some(27));

        let ru_lt_utf8 = "Ответ от 1.1.1.1: число байт=32 время<1мс TTL=57\r\n".as_bytes();
        assert_eq!(parse_ping_output(ru_lt_utf8), Some(1));

        // CP866 bytes for: "Ответ от 1.1.1.1: время=19мс TTL=57"
        let ru_cp866: Vec<u8> = vec![
            0x8E, 0xE2, 0xA2, 0xA5, 0xE2, b' ', 0xAE, 0xE2, b' ',
            b'1', b'.', b'1', b'.', b'1', b'.', b'1', b':', b' ',
            0xA2, 0xE0, 0xA5, 0xAC, 0xEF, b'=', b'1', b'9', 0xAC, 0xE1,
            b' ', b'T', b'T', b'L', b'=', b'5', b'7',
        ];
        assert_eq!(parse_ping_output(&ru_cp866), Some(19));

        // CP866 bytes for: "Среднее = 33 мсек"
        let ru_cp866_avg: Vec<u8> = vec![
            0x91, 0xE0, 0xA5, 0xA4, 0xAD, 0xA5, 0xA5, b' ', b'=', b' ',
            b'3', b'3', b' ', 0xAC, 0xE1, 0xA5, 0xAA,
        ];
        assert_eq!(parse_ping_output(&ru_cp866_avg), Some(33));

        let ru_timeout = "Превышен интервал ожидания для запроса.\r\n".as_bytes();
        assert_eq!(parse_ping_output(ru_timeout), None);

        let ru_unreach = "Ответ от 192.168.1.1: Заданный узел недоступен.\r\n".as_bytes();
        assert_eq!(parse_ping_output(ru_unreach), None);

        let en_timeout = b"Request timed out.\r\n";
        assert_eq!(parse_ping_output(en_timeout), None);
    }

    #[test]
    fn missing_icmp_does_not_mark_https_target_unavailable() {
        let strategies = all_strategies();
        let mut targets = Vec::new();
        for t in FIXED_TARGETS {
            let is_https = t.kind == TargetKind::HttpsAndPing;
            targets.push(TargetCheckResult {
                key: t.key.to_string(),
                label: t.label.to_string(),
                group: t.group,
                kind: t.kind,
                url: t.url.map(str::to_string),
                host: t.host.to_string(),
                http_ok: if is_https { Some(true) } else { None },
                http_status: if is_https { Some(200) } else { None },
                http_ms: if is_https { Some(120) } else { None },
                http_error: None,
                ping_ok: false,
                ping_ms: None,
                ping_error: Some("Нет ICMP-ответа".to_string()),
            });
        }

        let summary = summarize_strategy_result(&strategies[0], true, None, targets);
        assert_eq!(summary.discord_ok, 4);
        assert_eq!(summary.youtube_ok, 4);
        assert_eq!(summary.other_http_ok, 4);
        assert_eq!(summary.http_ok_total, 12);
        assert_eq!(summary.ping_ok_total, 0);
        assert!(is_eligible_winner(&summary));
    }

    #[test]
    fn ranking_prioritizes_discord_and_youtube_then_other_sites_then_latency() {
        let mut results = vec![
            // High other sites (4/4), low Discord+YouTube (2/8)
            make_mock_result(
                StrategyId::Preset2,
                true,
                1,
                1,
                4,
                Some(80),
                Some(80),
                16,
                Some(10),
            ),
            // Best Discord+YouTube (7/8), slower latency
            make_mock_result(
                StrategyId::Alt2,
                true,
                4,
                3,
                3,
                Some(290),
                Some(270),
                0,
                None,
            ),
            // Same Discord+YouTube (7/8), same other sites (3/4), faster latency -> should win!
            make_mock_result(
                StrategyId::Alt4,
                true,
                3,
                4,
                3,
                Some(140),
                Some(150),
                0,
                None,
            ),
            // Same Discord+YouTube (7/8), fewer other sites (1/4)
            make_mock_result(
                StrategyId::Alt3,
                true,
                4,
                3,
                1,
                Some(90),
                Some(90),
                16,
                Some(5),
            ),
        ];

        let winner = rank_and_select_winner(&mut results, false);
        assert_eq!(winner, Some(StrategyId::Alt4));
        assert_eq!(results[0].strategy_id, StrategyId::Alt4);
        assert_eq!(results[1].strategy_id, StrategyId::Alt2);
        assert_eq!(results[2].strategy_id, StrategyId::Alt3);
        assert_eq!(results[3].strategy_id, StrategyId::Preset2);
    }

    #[test]
    fn ranking_prefers_both_discord_and_youtube_on_equal_priority_sum() {
        let mut results = vec![
            make_mock_result(
                StrategyId::Preset2,
                true,
                4,
                0,
                4,
                Some(90),
                Some(90),
                16,
                Some(12),
            ),
            make_mock_result(
                StrategyId::Alt5,
                true,
                2,
                2,
                2,
                Some(200),
                Some(200),
                0,
                None,
            ),
        ];

        let winner = rank_and_select_winner(&mut results, false);
        assert_eq!(winner, Some(StrategyId::Alt5));
    }

    #[test]
    fn no_winner_when_zero_https_checks_succeeded_or_cancelled() {
        let mut no_https = vec![
            make_mock_result(StrategyId::Preset2, true, 0, 0, 0, None, None, 4, Some(15)),
            make_mock_result(StrategyId::Alt2, false, 0, 0, 0, None, None, 0, None),
        ];
        assert_eq!(rank_and_select_winner(&mut no_https, false), None);

        let mut cancelled = vec![make_mock_result(
            StrategyId::Alt3,
            true,
            4,
            4,
            4,
            Some(100),
            Some(100),
            16,
            Some(12),
        )];
        assert_eq!(rank_and_select_winner(&mut cancelled, true), None);

        let mut empty: Vec<StrategyTestResult> = Vec::new();
        assert_eq!(rank_and_select_winner(&mut empty, false), None);
    }

    #[test]
    fn main_web_pages_accept_only_2xx_and_3xx_and_reject_403_preserving_status() {
        let main_targets = [
            "DiscordMain",
            "YouTubeWeb",
            "YouTubeShort",
            "GoogleMain",
            "CloudflareWeb",
        ];

        for key in main_targets {
            for ok_code in [200u16, 204, 301, 302, 308] {
                let raw = format!("{ok_code}\t0.120");
                let parsed =
                    parse_curl_probe_output_for_target(key, raw.as_bytes(), b"", Some(0), 200);
                assert!(parsed.ok, "{key} must accept HTTP {ok_code}");
                assert_eq!(parsed.status, Some(ok_code));
                assert_eq!(parsed.latency_ms, Some(120));
                assert_eq!(parsed.error, None);
            }

            for fail_code in [100u16, 400, 403, 404, 405, 426, 429, 451, 503] {
                let raw = format!("{fail_code}\t0.120");
                let parsed =
                    parse_curl_probe_output_for_target(key, raw.as_bytes(), b"", Some(0), 200);
                assert!(!parsed.ok, "{key} must reject HTTP {fail_code}");
                assert_eq!(parsed.status, Some(fail_code));
                assert_eq!(parsed.latency_ms, Some(120));
                assert_eq!(parsed.error, Some(format!("HTTP {fail_code}")));
            }
        }
    }

    #[test]
    fn auxiliary_endpoints_accept_expected_tls_codes_and_reject_429_and_451() {
        let aux_targets = [
            "DiscordGateway",
            "DiscordCDN",
            "DiscordUpdates",
            "YouTubeImage",
            "YouTubeVideoRedirect",
            "GoogleGstatic",
            "CloudflareCDN",
        ];

        for key in aux_targets {
            for ok_code in [200u16, 302, 400, 403, 404, 405, 426] {
                let raw = format!("{ok_code}\t0,085");
                let parsed =
                    parse_curl_probe_output_for_target(key, raw.as_bytes(), b"", Some(0), 150);
                assert!(parsed.ok, "{key} must accept HTTP {ok_code}");
                assert_eq!(parsed.status, Some(ok_code));
                assert_eq!(parsed.latency_ms, Some(85));
                assert_eq!(parsed.error, None);
            }

            for fail_code in [100u16, 401, 429, 451, 500, 503] {
                let raw = format!("{fail_code}\t0.085");
                let parsed =
                    parse_curl_probe_output_for_target(key, raw.as_bytes(), b"", Some(0), 150);
                assert!(!parsed.ok, "{key} must reject HTTP {fail_code}");
                assert_eq!(parsed.status, Some(fail_code));
                assert_eq!(parsed.latency_ms, Some(85));
                assert_eq!(parsed.error, Some(format!("HTTP {fail_code}")));
            }
        }

        let rate_limited = parse_curl_probe_output(b"429\t0.140", b"", Some(0), 140);
        assert!(!rate_limited.ok);
        assert_eq!(rate_limited.status, Some(429));
        assert_eq!(rate_limited.error.as_deref(), Some("HTTP 429"));

        let blocked = parse_curl_probe_output(b"451\t0.140", b"", Some(0), 140);
        assert!(!blocked.ok);
        assert_eq!(blocked.status, Some(451));
        assert_eq!(blocked.error.as_deref(), Some("HTTP 451"));
    }

    #[test]
    fn no_winner_when_only_google_and_cloudflare_succeed() {
        let mut only_other = vec![
            make_mock_result(
                StrategyId::Preset2,
                true,
                0,
                0,
                4,
                None,
                Some(45),
                16,
                Some(10),
            ),
            make_mock_result(
                StrategyId::Alt2,
                true,
                0,
                0,
                2,
                None,
                Some(30),
                16,
                Some(8),
            ),
        ];

        assert!(!is_eligible_winner(&only_other[0]));
        assert!(!is_eligible_winner(&only_other[1]));
        assert_eq!(rank_and_select_winner(&mut only_other, false), None);

        let mut with_youtube = vec![
            make_mock_result(
                StrategyId::Preset2,
                true,
                0,
                0,
                4,
                None,
                Some(35),
                16,
                Some(9),
            ),
            make_mock_result(
                StrategyId::Alt3,
                true,
                0,
                1,
                0,
                Some(320),
                Some(320),
                0,
                None,
            ),
        ];

        let winner = rank_and_select_winner(&mut with_youtube, false);
        assert_eq!(winner, Some(StrategyId::Alt3));
        assert_eq!(with_youtube[0].strategy_id, StrategyId::Alt3);
    }

    #[test]
    fn main_page_403_does_not_count_as_success_or_produce_winner() {
        let strategies = all_strategies();
        let targets: Vec<TargetCheckResult> = FIXED_TARGETS
            .iter()
            .copied()
            .map(|t| {
                let (http_ok, http_status, http_ms, http_error) = match t.kind {
                    TargetKind::HttpsAndPing => {
                        let raw = match t.key {
                            "DiscordMain" | "YouTubeWeb" | "YouTubeShort" => b"403\t0.110".as_slice(),
                            "GoogleMain" | "CloudflareWeb" => b"200\t0.090".as_slice(),
                            "GoogleGstatic" | "CloudflareCDN" => b"404\t0.080".as_slice(),
                            "DiscordCDN" => b"451\t0.100".as_slice(),
                            "YouTubeImage" => b"429\t0.105".as_slice(),
                            _ => b"000\t3.000".as_slice(),
                        };
                        let exit_code = if raw.starts_with(b"000") {
                            Some(28)
                        } else {
                            Some(0)
                        };
                        let parsed = parse_curl_probe_output_for_target(
                            t.key, raw, b"", exit_code, 200,
                        );
                        (Some(parsed.ok), parsed.status, parsed.latency_ms, parsed.error)
                    }
                    TargetKind::PingOnly => (None, None, None, None),
                };

                TargetCheckResult {
                    key: t.key.to_string(),
                    label: t.label.to_string(),
                    group: t.group,
                    kind: t.kind,
                    url: t.url.map(str::to_string),
                    host: t.host.to_string(),
                    http_ok,
                    http_status,
                    http_ms,
                    http_error,
                    ping_ok: true,
                    ping_ms: Some(15),
                    ping_error: None,
                }
            })
            .collect();

        let summary = summarize_strategy_result(&strategies[0], true, None, targets);
        let discord_main = summary
            .targets
            .iter()
            .find(|t| t.key == "DiscordMain")
            .expect("DiscordMain target must be present");
        assert_eq!(discord_main.http_ok, Some(false));
        assert_eq!(discord_main.http_status, Some(403));
        assert_eq!(discord_main.http_error.as_deref(), Some("HTTP 403"));

        let gstatic = summary
            .targets
            .iter()
            .find(|t| t.key == "GoogleGstatic")
            .expect("GoogleGstatic target must be present");
        assert_eq!(gstatic.http_ok, Some(true));
        assert_eq!(gstatic.http_status, Some(404));

        assert_eq!(summary.discord_ok, 0);
        assert_eq!(summary.youtube_ok, 0);
        assert_eq!(summary.other_http_ok, 4);
        assert_eq!(summary.http_ok_total, 4);
        assert!(!is_eligible_winner(&summary));

        let mut ranked = vec![summary];
        assert_eq!(rank_and_select_winner(&mut ranked, false), None);
    }
}
