use std::cmp::Ordering;
use std::time::Duration;

use serde::Deserialize;

use crate::benchmark::{run_command_with_timeout, system32_exe};
use crate::models::UpdateInfo;

/// Официальный API-эндпоинт последнего релиза Nox (только чтение метаданных).
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Miha876/Nox/releases/latest";

/// Единственный разрешённый URL для открытия в системном браузере.
pub const GITHUB_LATEST_RELEASE_PAGE: &str = "https://github.com/Miha876/Nox/releases/latest";

const UPDATE_CONNECT_TIMEOUT_SECS: &str = "4";
const UPDATE_MAX_TIME_SECS: &str = "8";
const UPDATE_HARD_TIMEOUT: Duration = Duration::from_millis(9500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Vec<String>,
}

impl SemVer {
    /// Строгий разбор версии SemVer 2.0.0 с поддержкой необязательного префикса `v`/`V`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);

        if without_v.is_empty() {
            return None;
        }

        // Отделяем необязательные build-метаданные (+build)
        let (main_and_pre, build_opt) = match without_v.split_once('+') {
            Some((left, build)) => (left, Some(build)),
            None => (without_v, None),
        };
        if let Some(build) = build_opt {
            if build.is_empty()
                || !build
                    .split('.')
                    .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            {
                return None;
            }
        }

        // Отделяем необязательный prerelease (-alpha.1, -rc.2)
        let (core, pre_opt) = match main_and_pre.split_once('-') {
            Some((left, pre)) => (left, Some(pre)),
            None => (main_and_pre, None),
        };

        let mut core_parts = core.split('.');
        let major = parse_numeric_part(core_parts.next()?)?;
        let minor = parse_numeric_part(core_parts.next()?)?;
        let patch = parse_numeric_part(core_parts.next()?)?;
        if core_parts.next().is_some() {
            return None;
        }

        let mut prerelease = Vec::new();
        if let Some(pre) = pre_opt {
            if pre.is_empty() {
                return None;
            }
            for id in pre.split('.') {
                if id.is_empty()
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                if id.bytes().all(|b| b.is_ascii_digit()) && id.len() > 1 && id.starts_with('0') {
                    return None;
                }
                prerelease.push(id.to_string());
            }
        }

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }

    pub fn core_string(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse::<u64>().ok()
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_prerelease(&self.prerelease, &other.prerelease))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        // Стабильный релиз всегда выше prerelease той же версии
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (lhs, rhs) in a.iter().zip(b.iter()) {
                let lhs_num = lhs.parse::<u64>().ok();
                let rhs_num = rhs.parse::<u64>().ok();
                let ord = match (lhs_num, rhs_num) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    // По SemVer 2.0.0 числовые идентификаторы имеют меньший приоритет, чем буквенные
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => lhs.cmp(rhs),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Разбирает ответ `curl -w "\n%{http_code}"` на HTTP-код и тело JSON.
pub fn split_curl_body_and_status(stdout: &[u8]) -> Option<(u16, String)> {
    let text = String::from_utf8_lossy(stdout);
    let trimmed_end = text.trim_end_matches(['\r', '\n']);
    match trimmed_end.rsplit_once('\n') {
        Some((body, status_line)) => {
            let status = status_line.trim().parse::<u16>().ok()?;
            Some((status, body.trim_end_matches('\r').to_string()))
        }
        None => {
            let status = trimmed_end.trim().parse::<u16>().ok()?;
            Some((status, String::new()))
        }
    }
}

/// Оценивает ответ GitHub Releases API без сетевых запросов.
/// - `404` трактуется как отсутствие опубликованных релизов (`Ok(None)`, без ошибки).
/// - `draft`, `prerelease` и любые prerelease SemVer-теги игнорируются.
/// - Возвращает `Some(UpdateInfo)` только для строго более новой стабильной версии.
pub fn evaluate_release_response(
    current_version: &str,
    http_status: u16,
    body: &str,
) -> Result<Option<UpdateInfo>, String> {
    if http_status == 404 {
        return Ok(None);
    }
    if http_status != 200 {
        return Err(format!("GitHub Releases API вернул HTTP {http_status}"));
    }

    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("Некорректная текущая версия: {current_version}"))?;

    let payload: GitHubReleasePayload = serde_json::from_str(body)
        .map_err(|e| format!("Некорректный JSON GitHub Releases API: {e}"))?;

    if payload.draft || payload.prerelease {
        return Ok(None);
    }

    let Some(latest) = SemVer::parse(&payload.tag_name) else {
        return Ok(None);
    };

    if latest.is_prerelease() {
        return Ok(None);
    }

    if latest > current {
        let release_name = payload
            .name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(Some(UpdateInfo {
            current_version: current.core_string(),
            latest_version: latest.core_string(),
            tag_name: payload.tag_name.trim().to_string(),
            release_name,
            published_at: payload.published_at,
            release_url: GITHUB_LATEST_RELEASE_PAGE.to_string(),
        }))
    } else {
        Ok(None)
    }
}

/// Фоновая проверка наличия более нового стабильного релиза на GitHub.
/// Ничего не скачивает и не устанавливает.
pub fn check_latest_release(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let curl_exe = system32_exe("curl.exe");
    let user_agent = format!("Nox/{current_version}");
    let args = [
        "-q",
        "-s",
        "-S",
        "--connect-timeout",
        UPDATE_CONNECT_TIMEOUT_SECS,
        "--max-time",
        UPDATE_MAX_TIME_SECS,
        "--tlsv1.2",
        "--proto",
        "=https",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "X-GitHub-Api-Version: 2022-11-28",
        "-A",
        &user_agent,
        "-w",
        "\n%{http_code}",
        GITHUB_LATEST_RELEASE_API,
    ];

    let out = run_command_with_timeout(&curl_exe, &args, UPDATE_HARD_TIMEOUT, None)
        .map_err(|e| format!("Запрос проверки обновлений не выполнен: {e:?}"))?;

    if out.exit_code != Some(0) {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("curl завершился с кодом {:?}", out.exit_code)
        } else {
            err
        });
    }

    let (status, body) = split_curl_body_and_status(&out.stdout)
        .ok_or_else(|| "Не удалось разобрать HTTP-код ответа GitHub API".to_string())?;

    evaluate_release_response(current_version, status, &body)
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

/// Открывает во внешнем браузере строго фиксированную страницу последнего релиза Nox.
pub fn open_releases_page_external() -> Result<(), String> {
    #[cfg(windows)]
    {
        let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let url: Vec<u16> = GITHUB_LATEST_RELEASE_PAGE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            )
        };
        if result > 32 {
            Ok(())
        } else {
            Err(format!(
                "Не удалось открыть браузер (ShellExecuteW код {result})"
            ))
        }
    }

    #[cfg(not(windows))]
    {
        Err("Открытие внешнего браузера поддерживается только в Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_invalid_semver() {
        let v = SemVer::parse("v0.2.0").expect("valid");
        assert_eq!((v.major, v.minor, v.patch), (0, 2, 0));
        assert!(!v.is_prerelease());

        let v_upper = SemVer::parse("V1.10.3+build.42").expect("valid with build");
        assert_eq!((v_upper.major, v_upper.minor, v_upper.patch), (1, 10, 3));
        assert!(!v_upper.is_prerelease());

        let pre = SemVer::parse("0.3.0-rc.1").expect("valid prerelease");
        assert!(pre.is_prerelease());
        assert_eq!(pre.prerelease, vec!["rc", "1"]);

        assert!(SemVer::parse("").is_none());
        assert!(SemVer::parse("v").is_none());
        assert!(SemVer::parse("0.2").is_none());
        assert!(SemVer::parse("0.02.0").is_none());
        assert!(SemVer::parse("1.2.3.4").is_none());
        assert!(SemVer::parse("abc").is_none());
        assert!(SemVer::parse("0.2.0-").is_none());
        assert!(SemVer::parse("0.2.0+").is_none());
    }

    #[test]
    fn compares_semver_numerically_and_handles_prereleases() {
        assert!(SemVer::parse("0.10.0").unwrap() > SemVer::parse("0.2.0").unwrap());
        assert!(SemVer::parse("1.0.0").unwrap() > SemVer::parse("0.99.99").unwrap());
        assert!(SemVer::parse("0.2.1").unwrap() > SemVer::parse("0.2.0").unwrap());
        assert_eq!(
            SemVer::parse("v0.2.0+abc").unwrap(),
            SemVer::parse("0.2.0").unwrap()
        );
        assert!(SemVer::parse("0.2.0").unwrap() > SemVer::parse("0.2.0-rc.1").unwrap());
        assert!(SemVer::parse("0.2.0-beta.10").unwrap() > SemVer::parse("0.2.0-beta.2").unwrap());
    }

    #[test]
    fn treats_404_as_no_update_without_error() {
        let res = evaluate_release_response("0.2.0", 404, r#"{"message":"Not Found"}"#);
        assert_eq!(res, Ok(None));
    }

    #[test]
    fn detects_only_newer_stable_releases() {
        let newer = r#"{
            "tag_name": "v0.10.0",
            "name": "Nox 0.10.0",
            "published_at": "2026-12-25T10:00:00Z",
            "draft": false,
            "prerelease": false
        }"#;
        let info = evaluate_release_response("0.2.0", 200, newer)
            .expect("ok")
            .expect("should detect update");
        assert_eq!(info.current_version, "0.2.0");
        assert_eq!(info.latest_version, "0.10.0");
        assert_eq!(info.release_url, GITHUB_LATEST_RELEASE_PAGE);

        let same = r#"{"tag_name":"v0.2.0","draft":false,"prerelease":false}"#;
        assert_eq!(evaluate_release_response("0.2.0", 200, same), Ok(None));

        let older = r#"{"tag_name":"v0.1.9","draft":false,"prerelease":false}"#;
        assert_eq!(evaluate_release_response("0.2.0", 200, older), Ok(None));

        let pre_flag = r#"{"tag_name":"v0.3.0","draft":false,"prerelease":true}"#;
        assert_eq!(evaluate_release_response("0.2.0", 200, pre_flag), Ok(None));

        let draft_flag = r#"{"tag_name":"v0.3.0","draft":true,"prerelease":false}"#;
        assert_eq!(evaluate_release_response("0.2.0", 200, draft_flag), Ok(None));

        let pre_tag = r#"{"tag_name":"v0.3.0-beta.1","draft":false,"prerelease":false}"#;
        assert_eq!(evaluate_release_response("0.2.0", 200, pre_tag), Ok(None));
    }

    #[test]
    fn splits_curl_body_and_http_status() {
        let raw = b"{\"tag_name\":\"v0.3.0\"}\r\n200\r\n";
        let (status, body) = split_curl_body_and_status(raw).expect("split");
        assert_eq!(status, 200);
        assert_eq!(body, r#"{"tag_name":"v0.3.0"}"#);

        let only_404 = b"\n404";
        let (status404, body404) = split_curl_body_and_status(only_404).expect("split 404");
        assert_eq!(status404, 404);
        assert!(body404.is_empty());
    }
}
