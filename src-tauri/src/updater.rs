use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::benchmark::{run_command_with_timeout, system32_exe};
use crate::models::UpdateInfo;

/// Официальный API-эндпоинт последнего релиза Nox (только чтение метаданных).
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Miha876/Nox/releases/latest";

/// Единственный разрешённый URL для открытия в системном браузере.
pub const GITHUB_LATEST_RELEASE_PAGE: &str = "https://github.com/Miha876/Nox/releases/latest";

/// Строгий префикс официальных загрузок релизов Nox.
pub const GITHUB_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/Miha876/Nox/releases/download/";

const UPDATE_CONNECT_TIMEOUT_SECS: &str = "4";
const UPDATE_MAX_TIME_SECS: &str = "8";
const UPDATE_HARD_TIMEOUT: Duration = Duration::from_millis(9500);
const DOWNLOAD_SUMS_HARD_TIMEOUT: Duration = Duration::from_secs(35);
const DOWNLOAD_INSTALLER_HARD_TIMEOUT: Duration = Duration::from_secs(190);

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
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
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
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

fn is_safe_official_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with(GITHUB_RELEASE_DOWNLOAD_PREFIX)
        && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn is_safe_installer_filename(name: &str) -> bool {
    name.starts_with("Nox-Setup-")
        && name.ends_with("-x64.exe")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

/// Строго извлекает ожидаемый 64-символьный SHA-256 хеш для заданного файла из `SHA256SUMS.txt`.
pub fn parse_sha256_for_filename(sums_content: &str, expected_filename: &str) -> Option<String> {
    let target = expected_filename.trim();
    if target.is_empty() {
        return None;
    }

    for line in sums_content.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let raw_name = parts.next()?;
        let name = raw_name.trim_start_matches('*');
        if parts.next().is_some() {
            continue;
        }
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(target)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Вычисляет SHA-256 файла на диске (строчные hex-символы).
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Ошибка чтения {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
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

        let expected_installer = format!("Nox-Setup-{}-x64.exe", latest.core_string());
        let installer_url = payload
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&expected_installer))
            .map(|a| a.browser_download_url.trim().to_string())
            .filter(|u| is_safe_official_download_url(u));
        let sha256sums_url = payload
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
            .map(|a| a.browser_download_url.trim().to_string())
            .filter(|u| is_safe_official_download_url(u));
        let installer_filename = installer_url
            .as_ref()
            .zip(sha256sums_url.as_ref())
            .map(|_| expected_installer);

        Ok(Some(UpdateInfo {
            current_version: current.core_string(),
            latest_version: latest.core_string(),
            tag_name: payload.tag_name.trim().to_string(),
            release_name,
            published_at: payload.published_at,
            release_url: GITHUB_LATEST_RELEASE_PAGE.to_string(),
            installer_url,
            sha256sums_url,
            installer_filename,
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

/// Скачивает официальный установщик Nox и `SHA256SUMS.txt` с GitHub Releases,
/// строго сверяет SHA-256 и запускает установщик.
pub fn download_and_launch_installer(info: &UpdateInfo) -> Result<PathBuf, String> {
    let installer_url = info
        .installer_url
        .as_deref()
        .ok_or_else(|| "В релизе отсутствует ссылка на установщик Windows x64".to_string())?;
    let sums_url = info
        .sha256sums_url
        .as_deref()
        .ok_or_else(|| "В релизе отсутствует файл SHA256SUMS.txt".to_string())?;
    let filename = info
        .installer_filename
        .as_deref()
        .ok_or_else(|| "Не указано имя файла установщика".to_string())?;

    if !is_safe_official_download_url(installer_url) || !is_safe_official_download_url(sums_url) {
        return Err("Отказано: ссылка загрузки не относится к официальным релизам Nox".to_string());
    }
    if !is_safe_installer_filename(filename) {
        return Err("Отказано: недопустимое имя файла установщика".to_string());
    }

    let curl_exe = system32_exe("curl.exe");
    let user_agent = format!("Nox/{}", info.current_version);

    // 1. Скачиваем SHA256SUMS.txt
    let sums_args = [
        "-q",
        "-s",
        "-S",
        "-L",
        "--fail",
        "--tlsv1.2",
        "--proto",
        "=https",
        "--max-redirs",
        "5",
        "--connect-timeout",
        "10",
        "--max-time",
        "30",
        "-A",
        &user_agent,
        sums_url,
    ];
    let sums_out = run_command_with_timeout(&curl_exe, &sums_args, DOWNLOAD_SUMS_HARD_TIMEOUT, None)
        .map_err(|e| format!("Не удалось загрузить SHA256SUMS.txt: {e:?}"))?;
    if sums_out.exit_code != Some(0) {
        let err = String::from_utf8_lossy(&sums_out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Ошибка загрузки SHA256SUMS.txt (код {:?})", sums_out.exit_code)
        } else {
            format!("Ошибка загрузки SHA256SUMS.txt: {err}")
        });
    }
    let sums_text = String::from_utf8_lossy(&sums_out.stdout);
    let expected_sha = parse_sha256_for_filename(&sums_text, filename).ok_or_else(|| {
        format!("В SHA256SUMS.txt не найдена корректная сумма для {filename}")
    })?;

    // 2. Скачиваем установщик во временный каталог
    let update_dir = std::env::temp_dir().join("Nox-Update");
    fs::create_dir_all(&update_dir)
        .map_err(|e| format!("Не удалось создать временный каталог обновления: {e}"))?;
    let part_path = update_dir.join(format!("{filename}.part"));
    let final_path = update_dir.join(filename);
    let _ = fs::remove_file(&part_path);

    let part_str = part_path.to_string_lossy().to_string();
    let dl_args = [
        "-q",
        "-s",
        "-S",
        "-L",
        "--fail",
        "--tlsv1.2",
        "--proto",
        "=https",
        "--max-redirs",
        "5",
        "--connect-timeout",
        "10",
        "--max-time",
        "180",
        "-A",
        &user_agent,
        "-o",
        &part_str,
        installer_url,
    ];
    let dl_out = run_command_with_timeout(&curl_exe, &dl_args, DOWNLOAD_INSTALLER_HARD_TIMEOUT, None)
        .map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("Не удалось скачать установщик: {e:?}")
        })?;
    if dl_out.exit_code != Some(0) {
        let _ = fs::remove_file(&part_path);
        let err = String::from_utf8_lossy(&dl_out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Ошибка скачивания установщика (код {:?})", dl_out.exit_code)
        } else {
            format!("Ошибка скачивания установщика: {err}")
        });
    }

    // 3. Проверяем SHA-256 скачанного установщика
    let actual_sha = compute_file_sha256(&part_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        e
    })?;
    if actual_sha != expected_sha {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "Несовпадение SHA-256 установщика (ожидался {expected_sha}, получен {actual_sha})"
        ));
    }

    // 4. Атомарно переименовываем и запускаем установщик
    let _ = fs::remove_file(&final_path);
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Не удалось подготовить файл установщика: {e}"))?;

    Command::new(&final_path)
        .spawn()
        .map_err(|e| format!("Не удалось запустить установщик {}: {e}", final_path.display()))?;

    Ok(final_path)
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

    #[test]
    fn extracts_official_installer_and_sha256sums_assets_only() {
        let official_json = r#"{
            "tag_name": "v0.2.5",
            "name": "Nox v0.2.5",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "Nox-Setup-0.2.5-x64.exe",
                    "browser_download_url": "https://github.com/Miha876/Nox/releases/download/v0.2.5/Nox-Setup-0.2.5-x64.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/Miha876/Nox/releases/download/v0.2.5/SHA256SUMS.txt"
                }
            ]
        }"#;
        let info = evaluate_release_response("0.2.4", 200, official_json)
            .expect("ok")
            .expect("update expected");
        assert_eq!(info.installer_filename.as_deref(), Some("Nox-Setup-0.2.5-x64.exe"));
        assert!(info.installer_url.is_some());
        assert!(info.sha256sums_url.is_some());

        let foreign_json = r#"{
            "tag_name": "v0.2.5",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "Nox-Setup-0.2.5-x64.exe",
                    "browser_download_url": "https://evil.example/Nox-Setup-0.2.5-x64.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://evil.example/SHA256SUMS.txt"
                }
            ]
        }"#;
        let info_foreign = evaluate_release_response("0.2.4", 200, foreign_json)
            .expect("ok")
            .expect("update metadata still valid");
        assert!(info_foreign.installer_url.is_none());
        assert!(info_foreign.sha256sums_url.is_none());
        assert!(info_foreign.installer_filename.is_none());
    }

    #[test]
    fn parses_sha256sums_lines_strictly() {
        let valid_hash = "5733610A33F0DBDCBF3F4CCEE1D3F4F1A3AF4D088D1C15FEFC4CBADEB5718176";
        let text = format!(
            "# comment\n{valid_hash}  Nox-Setup-0.2.5-x64.exe\n1234  other.exe\n"
        );
        assert_eq!(
            parse_sha256_for_filename(&text, "Nox-Setup-0.2.5-x64.exe"),
            Some(valid_hash.to_ascii_lowercase())
        );
        assert!(parse_sha256_for_filename(&text, "Nox-Setup-0.2.4-x64.exe").is_none());
        assert!(parse_sha256_for_filename("not-a-hash  Nox-Setup-0.2.5-x64.exe", "Nox-Setup-0.2.5-x64.exe").is_none());
    }

    #[test]
    fn computes_file_sha256_correctly() {
        let path = std::env::temp_dir().join("nox_updater_sha256_test.tmp");
        fs::write(&path, b"abc").expect("write tmp");
        let got = compute_file_sha256(&path).expect("hash");
        let _ = fs::remove_file(&path);
        assert_eq!(
            got,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
