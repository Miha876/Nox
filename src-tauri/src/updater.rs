use std::cmp::Ordering;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::Once;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use sha2::{Digest, Sha256, Sha384, Sha512};
use sigstore_crypto::{CryptoProvider, Error as CryptoError, HashContext, SigningScheme};
use sigstore_trust_root::{TrustedRoot, SIGSTORE_PRODUCTION_TRUSTED_ROOT};
use sigstore_types::{Artifact, Bundle, HashAlgorithm, Sha256Hash, SignatureContent};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, Verifier};

use crate::benchmark::{run_command_with_timeout, system32_exe};
use crate::models::UpdateInfo;

/// Официальный API-эндпоинт последнего релиза Nox (только чтение метаданных).
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Miha876/Nox/releases/latest";

/// Официальный API-эндпоинт GitHub Build Provenance Attestations для Nox.
pub const GITHUB_ATTESTATIONS_API_PREFIX: &str =
    "https://api.github.com/repos/Miha876/Nox/attestations/sha256:";

/// Ожидаемый источник официальной сборки в аттестации SLSA и сертификате Fulcio.
pub const EXPECTED_WORKFLOW_REPOSITORY: &str = "https://github.com/Miha876/Nox";
pub const EXPECTED_WORKFLOW_PATH: &str = ".github/workflows/release.yml";
pub const EXPECTED_OIDC_ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Единственный разрешённый URL для открытия в системном браузере.
pub const GITHUB_LATEST_RELEASE_PAGE: &str = "https://github.com/Miha876/Nox/releases/latest";

/// Строгий префикс официальных загрузок релизов Nox.
pub const GITHUB_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/Miha876/Nox/releases/download/";

/// Жёсткий верхний предел размера скачиваемого установщика (64 МиБ).
pub const MAX_INSTALLER_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INSTALLER_BYTES_STR: &str = "67108864";

const UPDATE_CONNECT_TIMEOUT_SECS: &str = "4";
const UPDATE_MAX_TIME_SECS: &str = "8";
const UPDATE_HARD_TIMEOUT: Duration = Duration::from_millis(9500);
const DOWNLOAD_SUMS_HARD_TIMEOUT: Duration = Duration::from_secs(35);
const DOWNLOAD_ATTESTATION_HARD_TIMEOUT: Duration = Duration::from_secs(25);
const DOWNLOAD_INSTALLER_HARD_TIMEOUT: Duration = Duration::from_secs(190);
const STALE_STAGE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

static STAGING_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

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
                || !build.split('.').all(|id| {
                    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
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
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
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
    #[serde(default)]
    digest: Option<String>,
}

fn parse_asset_sha256_digest(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    let hex = trimmed.strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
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
    let file =
        File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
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
        let installer_asset = payload
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&expected_installer));
        let installer_url = installer_asset
            .map(|a| a.browser_download_url.trim().to_string())
            .filter(|u| is_safe_official_download_url(u));
        let installer_api_sha256 =
            installer_asset.and_then(|a| parse_asset_sha256_digest(a.digest.as_deref()));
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
            installer_api_sha256,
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

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Проверяет, что ни сам путь, ни один из его существующих родительских каталогов
/// не является символической ссылкой, junction или reparse point.
pub fn validate_no_reparse_in_tree(path: &Path) -> Result<(), String> {
    let mut current = Some(path);
    while let Some(p) = current {
        // Пропускаем корень диска / пустой путь
        if p.as_os_str().is_empty() || p.parent().is_none() {
            break;
        }
        match fs::symlink_metadata(p) {
            Ok(meta) => {
                if is_reparse_or_symlink(&meta) {
                    return Err(format!(
                        "Отказано: обнаружена ссылка или reparse point в пути обновления: {}",
                        p.display()
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "Не удалось проверить атрибуты пути {}: {e}",
                    p.display()
                ));
            }
        }
        current = p.parent();
    }
    Ok(())
}

/// Возвращает доверенный каталог для staging обновлений рядом с `Nox.exe`
/// (защищённый правами администратора каталог установки, НЕ `%TEMP%`).
pub fn resolve_trusted_update_root() -> Result<PathBuf, String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к Nox.exe: {e}"))?;
    let install_dir = exe_path
        .parent()
        .ok_or_else(|| "Не удалось определить каталог установки Nox".to_string())?;
    Ok(install_dir.join("_updates"))
}

fn sanitize_stage_segment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "release".to_string()
    } else {
        cleaned
    }
}

/// RAII-охранник уникального каталога staging обновления: при ошибке или отмене удаляет каталог.
pub struct StagingDirGuard {
    path: PathBuf,
    keep_on_drop: bool,
}

impl StagingDirGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn disarm(&mut self) {
        self.keep_on_drop = true;
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if !self.keep_on_drop {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn cleanup_stale_staging_dirs(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("stage-") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            continue;
        }
        let is_stale = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map(|age| age >= STALE_STAGE_MAX_AGE)
            .unwrap_or(false);
        if is_stale {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Создаёт точный staging-каталог строго эксклюзивно; при любом уже существующем пути возвращает ошибку.
pub fn create_exclusive_staging_dir_exact(stage_path: &Path) -> Result<StagingDirGuard, String> {
    if let Some(parent) = stage_path.parent() {
        validate_no_reparse_in_tree(parent)?;
    }
    match fs::symlink_metadata(stage_path) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) {
                return Err(format!(
                    "Отказано: путь staging обновления является ссылкой или reparse point: {}",
                    stage_path.display()
                ));
            }
            return Err(format!(
                "Отказано: путь staging обновления уже существует: {}",
                stage_path.display()
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "Не удалось проверить путь staging обновления {}: {e}",
                stage_path.display()
            ));
        }
    }

    fs::create_dir(stage_path).map_err(|e| {
        format!(
            "Не удалось эксклюзивно создать каталог staging {}: {e}",
            stage_path.display()
        )
    })?;
    validate_no_reparse_in_tree(stage_path)?;
    Ok(StagingDirGuard {
        path: stage_path.to_path_buf(),
        keep_on_drop: false,
    })
}

/// Готовит защищённый корень обновлений и создаёт внутри него уникальный staging-каталог.
pub fn prepare_exclusive_staging_dir(base: &Path, tag: &str) -> Result<StagingDirGuard, String> {
    if let Some(parent) = base.parent() {
        validate_no_reparse_in_tree(parent)?;
    }
    match fs::symlink_metadata(base) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) {
                return Err(format!(
                    "Отказано: корневой каталог обновлений является ссылкой или reparse point: {}",
                    base.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "Отказано: корневой путь обновлений не является каталогом: {}",
                    base.display()
                ));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            fs::create_dir(base).map_err(|err| {
                format!(
                    "Не удалось создать защищённый каталог обновлений {}: {err}",
                    base.display()
                )
            })?;
        }
        Err(e) => {
            return Err(format!(
                "Не удалось проверить каталог обновлений {}: {e}",
                base.display()
            ));
        }
    }
    validate_no_reparse_in_tree(base)?;
    cleanup_stale_staging_dirs(base);

    let safe_tag = sanitize_stage_segment(tag);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = STAGING_DIR_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let stage_path = base.join(format!("stage-{safe_tag}-{pid}-{nanos}-{seq}"));
    create_exclusive_staging_dir_exact(&stage_path)
}

fn create_exclusive_placeholder_file(path: &Path) -> Result<(), String> {
    validate_no_reparse_in_tree(path)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            format!(
                "Отказано: не удалось эксклюзивно создать файл обновления {}: {e}",
                path.display()
            )
        })?;
    drop(file);
    Ok(())
}

fn validate_downloaded_installer_file(path: &Path) -> Result<u64, String> {
    validate_no_reparse_in_tree(path)?;
    let meta = fs::symlink_metadata(path).map_err(|e| {
        format!(
            "Не удалось проверить файл установщика {}: {e}",
            path.display()
        )
    })?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        return Err("Отказано: скачанный файл установщика не является обычным файлом".to_string());
    }
    let len = meta.len();
    if len == 0 {
        return Err("Отказано: скачанный файл установщика пуст".to_string());
    }
    if len > MAX_INSTALLER_BYTES {
        return Err(format!(
            "Отказано: размер установщика ({len} байт) превышает лимит {MAX_INSTALLER_BYTES} байт"
        ));
    }
    Ok(len)
}

/// Чисто-Rust криптопровайдер для `sigstore-crypto` на базе RustCrypto (`sha2`, `p256`, `p384`, `ed25519-dalek`).
/// Не требует `aws-lc-rs`, CMake, NASM или внешних CLI-утилит у пользователя.
#[derive(Debug)]
struct RustCryptoProvider;

struct Sha256Ctx(Sha256);
struct Sha384Ctx(Sha384);
struct Sha512Ctx(Sha512);

impl HashContext for Sha256Ctx {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn finalize(self: Box<Self>) -> Vec<u8> {
        self.0.finalize().to_vec()
    }
}

impl HashContext for Sha384Ctx {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn finalize(self: Box<Self>) -> Vec<u8> {
        self.0.finalize().to_vec()
    }
}

impl HashContext for Sha512Ctx {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn finalize(self: Box<Self>) -> Vec<u8> {
        self.0.finalize().to_vec()
    }
}

impl CryptoProvider for RustCryptoProvider {
    fn hash(&self, algorithm: HashAlgorithm) -> Result<Box<dyn HashContext>, CryptoError> {
        match algorithm {
            HashAlgorithm::Sha2256 => Ok(Box::new(Sha256Ctx(Sha256::new()))),
            HashAlgorithm::Sha2384 => Ok(Box::new(Sha384Ctx(Sha384::new()))),
            HashAlgorithm::Sha2512 => Ok(Box::new(Sha512Ctx(Sha512::new()))),
            other => Err(CryptoError::UnsupportedAlgorithm(format!(
                "unsupported hash algorithm: {other:?}"
            ))),
        }
    }

    fn sha256(&self, data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }

    fn sha384(&self, data: &[u8]) -> [u8; 48] {
        Sha384::digest(data).into()
    }

    fn sha512(&self, data: &[u8]) -> [u8; 64] {
        Sha512::digest(data).into()
    }

    fn verify_raw(
        &self,
        scheme: SigningScheme,
        spki_pubkey_bytes: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        match scheme {
            SigningScheme::EcdsaP256Sha256 => {
                use p256::ecdsa::{signature::Verifier as _, Signature, VerifyingKey};
                let vk = VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|e| CryptoError::InvalidKey(format!("P-256 key: {e}")))?;
                let sig = Signature::from_der(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                vk.verify(data, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            SigningScheme::EcdsaP256Sha384 => {
                let digest = self.sha384(data);
                self.verify_prehashed(scheme, spki_pubkey_bytes, &digest, signature)
            }
            SigningScheme::EcdsaP384Sha384 => {
                use p384::ecdsa::{signature::Verifier as _, Signature, VerifyingKey};
                let vk = VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|e| CryptoError::InvalidKey(format!("P-384 key: {e}")))?;
                let sig = Signature::from_der(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                vk.verify(data, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            SigningScheme::EcdsaP384Sha256 => {
                let digest = self.sha256(data);
                self.verify_prehashed(scheme, spki_pubkey_bytes, &digest, signature)
            }
            SigningScheme::Ed25519 => {
                let pk: [u8; 32] = spki_pubkey_bytes
                    .try_into()
                    .map_err(|_| CryptoError::InvalidKey("Ed25519 key must be 32 bytes".into()))?;
                let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk)
                    .map_err(|e| CryptoError::InvalidKey(format!("Ed25519 key: {e}")))?;
                let sig = ed25519_dalek::Signature::from_slice(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                vk.verify_strict(data, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            SigningScheme::Ed25519Ph => {
                let pk: [u8; 32] = spki_pubkey_bytes
                    .try_into()
                    .map_err(|_| CryptoError::InvalidKey("Ed25519 key must be 32 bytes".into()))?;
                let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk)
                    .map_err(|e| CryptoError::InvalidKey(format!("Ed25519 key: {e}")))?;
                let sig = ed25519_dalek::Signature::from_slice(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                let prehashed = Sha512::new_with_prefix(data);
                vk.verify_prehashed_strict(prehashed, None, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            other => Err(CryptoError::UnsupportedAlgorithm(format!(
                "unsupported signing scheme: {other:?}"
            ))),
        }
    }

    fn verify_prehashed(
        &self,
        scheme: SigningScheme,
        spki_pubkey_bytes: &[u8],
        digest: &[u8],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        match scheme {
            SigningScheme::EcdsaP256Sha256 | SigningScheme::EcdsaP256Sha384 => {
                use p256::ecdsa::{
                    signature::hazmat::PrehashVerifier as _, Signature, VerifyingKey,
                };
                let vk = VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|e| CryptoError::InvalidKey(format!("P-256 key: {e}")))?;
                let sig = Signature::from_der(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                vk.verify_prehash(digest, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            SigningScheme::EcdsaP384Sha256 | SigningScheme::EcdsaP384Sha384 => {
                use p384::ecdsa::{
                    signature::hazmat::PrehashVerifier as _, Signature, VerifyingKey,
                };
                let vk = VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|e| CryptoError::InvalidKey(format!("P-384 key: {e}")))?;
                let sig = Signature::from_der(signature)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })?;
                vk.verify_prehash(digest, &sig)
                    .map_err(|_| CryptoError::SignatureInvalid { scheme })
            }
            other => Err(CryptoError::UnsupportedAlgorithm(format!(
                "unsupported prehashed signing scheme: {other:?}"
            ))),
        }
    }
}

static RUST_CRYPTO_PROVIDER: RustCryptoProvider = RustCryptoProvider;
static CRYPTO_PROVIDER_INIT: Once = Once::new();

fn ensure_crypto_provider_installed() {
    CRYPTO_PROVIDER_INIT.call_once(|| {
        let _ = sigstore_crypto::install_default_provider(&RUST_CRYPTO_PROVIDER);
    });
}

/// Строго формирует ожидаемый git ref релизного тега (`refs/tags/vX.Y.Z`)
/// и проверяет соответствие имени файла установщика версии тега.
fn expected_release_ref(expected_tag: &str, expected_filename: &str) -> Result<String, String> {
    let tag = expected_tag.trim();
    if !tag.starts_with('v')
        || tag.contains('/')
        || tag.contains('\\')
        || tag.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "Отказано: недопустимый релизный тег для проверки аттестации: {expected_tag}"
        ));
    }
    let ver = SemVer::parse(tag)
        .ok_or_else(|| format!("Отказано: релизный тег не соответствует SemVer: {expected_tag}"))?;
    if ver.is_prerelease() {
        return Err(format!(
            "Отказано: предварительные релизы не допускаются к автообновлению: {expected_tag}"
        ));
    }
    let expected_name = format!("Nox-Setup-{}-x64.exe", ver.core_string());
    if !expected_filename
        .trim()
        .eq_ignore_ascii_case(&expected_name)
    {
        return Err(format!(
            "Отказано: имя установщика ({expected_filename}) не соответствует релизному тегу ({expected_tag})"
        ));
    }
    Ok(format!("refs/tags/{tag}"))
}

fn uri_matches_repo_prefix(actual: &str, expected_repo: &str, expected_suffix: &str) -> bool {
    if actual.len() != expected_repo.len() + expected_suffix.len() {
        return false;
    }
    let Some((repo_part, suffix_part)) = actual.split_at_checked(expected_repo.len()) else {
        return false;
    };
    repo_part.eq_ignore_ascii_case(expected_repo) && suffix_part == expected_suffix
}

#[allow(clippy::too_many_arguments)]
fn verify_github_attestation_response_with_root(
    http_status: u16,
    body: &str,
    expected_sha256: &str,
    expected_ref: &str,
    expected_filename: &str,
    expected_repo: &str,
    expected_workflow_path: &str,
    trusted_root: &TrustedRoot,
) -> Result<(), String> {
    ensure_crypto_provider_installed();

    if http_status == 404 {
        return Err(
            "Отказано: для этого установщика отсутствует аттестация происхождения GitHub Build Provenance"
                .to_string(),
        );
    }
    if http_status != 200 {
        return Err(format!(
            "Не удалось проверить аттестацию сборки (HTTP {http_status})"
        ));
    }

    let expected_hex = expected_sha256.trim().to_ascii_lowercase();
    let expected_digest = Sha256Hash::from_hex(&expected_hex)
        .map_err(|e| format!("Некорректный SHA-256 для проверки аттестации: {e}"))?;

    if expected_filename.trim().is_empty() || expected_ref.trim().is_empty() {
        return Err("Не заданы имя файла или ожидаемый ref для проверки аттестации".to_string());
    }

    let root_json: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| format!("Некорректный JSON ответа аттестаций GitHub: {e}"))?;
    let Some(attestations) = root_json.get("attestations").and_then(|v| v.as_array()) else {
        return Err("Отказано: ответ аттестаций GitHub не содержит список записей".to_string());
    };
    if attestations.is_empty() {
        return Err("Отказано: список аттестаций GitHub пуст".to_string());
    }

    let verifier = Verifier::new(trusted_root)
        .map_err(|e| format!("Не удалось инициализировать верификатор Sigstore: {e}"))?;

    let expected_suffix = format!("/{expected_workflow_path}@{expected_ref}");
    let expected_signer_uri = format!("{expected_repo}{expected_suffix}");
    let policy = VerificationPolicy::new(
        IdentityMatcher::Uri(expected_signer_uri.clone()),
        EXPECTED_OIDC_ISSUER,
    );

    let mut last_reason = String::new();

    for (idx, entry) in attestations.iter().enumerate() {
        let Some(bundle_value) = entry.get("bundle") else {
            last_reason = format!("аттестация #{idx}: отсутствует поле bundle");
            continue;
        };
        let bundle: Bundle = match serde_json::from_value(bundle_value.clone()) {
            Ok(b) => b,
            Err(e) => {
                last_reason =
                    format!("аттестация #{idx}: некорректный формат Sigstore bundle ({e})");
                continue;
            }
        };

        let result =
            match verifier.verify(Artifact::Digest(expected_digest.into()), &bundle, &policy) {
                Ok(r) => r,
                Err(e) => {
                    last_reason =
                        format!("аттестация #{idx}: криптографическая проверка не пройдена ({e})");
                    continue;
                }
            };

        if !result.certificate_verified()
            || !result.sct_verified()
            || !result.tlog_verified()
            || !result.identity_policy_checked()
        {
            last_reason = format!(
                "аттестация #{idx}: не подтверждены все криптографические гарантии (cert={}, sct={}, tlog={}, policy={})",
                result.certificate_verified(),
                result.sct_verified(),
                result.tlog_verified(),
                result.identity_policy_checked()
            );
            continue;
        }

        let Some(cert) = result.certificate() else {
            last_reason = format!("аттестация #{idx}: отсутствует сертификат Fulcio");
            continue;
        };
        let claims = &cert.ci_claims;
        let repo_claim_ok = claims
            .source_repository_uri
            .as_deref()
            .map(|r| r.eq_ignore_ascii_case(expected_repo))
            .unwrap_or(false);
        let ref_claim_ok = claims
            .source_repository_ref
            .as_deref()
            .map(|r| r == expected_ref)
            .unwrap_or(false);
        let signer_claim_ok = claims
            .build_signer_uri
            .as_deref()
            .map(|s| uri_matches_repo_prefix(s, expected_repo, &expected_suffix))
            .unwrap_or(false);
        let config_claim_ok = claims
            .build_config_uri
            .as_deref()
            .map(|s| uri_matches_repo_prefix(s, expected_repo, &expected_suffix))
            .unwrap_or(false);
        if !(repo_claim_ok && ref_claim_ok && signer_claim_ok && config_claim_ok) {
            last_reason = format!(
                "аттестация #{idx}: claims сертификата Fulcio не соответствуют {expected_signer_uri}"
            );
            continue;
        }

        // Извлекаем payload ТОЛЬКО из уже криптографически проверенного DSSE-конверта.
        let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
            last_reason = format!("аттестация #{idx}: ожидался подписанный DSSE-конверт");
            continue;
        };
        if envelope.payload_type != "application/vnd.in-toto+json" {
            last_reason = format!(
                "аттестация #{idx}: неожиданный DSSE payloadType ({})",
                envelope.payload_type
            );
            continue;
        }
        let stmt: serde_json::Value = match serde_json::from_slice(envelope.payload.as_bytes()) {
            Ok(v) => v,
            Err(e) => {
                last_reason = format!("аттестация #{idx}: невалидный JSON in-toto statement ({e})");
                continue;
            }
        };

        let type_ok =
            stmt.get("_type").and_then(|v| v.as_str()) == Some("https://in-toto.io/Statement/v1");
        let pred_ok = stmt.get("predicateType").and_then(|v| v.as_str())
            == Some("https://slsa.dev/provenance/v1");
        if !(type_ok && pred_ok) {
            last_reason = format!("аттестация #{idx}: неподдерживаемый тип SLSA statement");
            continue;
        }

        let subject_matches = stmt
            .get("subject")
            .and_then(|v| v.as_array())
            .map(|subs| {
                subs.iter().any(|s| {
                    let name_ok = s
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|n| n.eq_ignore_ascii_case(expected_filename))
                        .unwrap_or(false);
                    let digest_ok = s
                        .get("digest")
                        .and_then(|d| d.get("sha256"))
                        .and_then(|h| h.as_str())
                        .map(|h| h.eq_ignore_ascii_case(&expected_hex))
                        .unwrap_or(false);
                    name_ok && digest_ok
                })
            })
            .unwrap_or(false);
        if !subject_matches {
            last_reason = format!(
                "аттестация #{idx}: subject не совпадает с файлом {expected_filename} и SHA-256"
            );
            continue;
        }

        let wf = stmt
            .get("predicate")
            .and_then(|p| p.get("buildDefinition"))
            .and_then(|bd| bd.get("externalParameters"))
            .and_then(|ep| ep.get("workflow"));
        let wf_repo_ok = wf
            .and_then(|w| w.get("repository"))
            .and_then(|v| v.as_str())
            .map(|r| r.eq_ignore_ascii_case(expected_repo))
            .unwrap_or(false);
        let wf_path_ok = wf
            .and_then(|w| w.get("path"))
            .and_then(|v| v.as_str())
            .map(|p| p == expected_workflow_path)
            .unwrap_or(false);
        let wf_ref_ok = wf
            .and_then(|w| w.get("ref"))
            .and_then(|v| v.as_str())
            .map(|r| r == expected_ref)
            .unwrap_or(false);

        if wf_repo_ok && wf_path_ok && wf_ref_ok {
            return Ok(());
        }
        last_reason = format!(
            "аттестация #{idx}: workflow provenance не совпадает с {expected_repo}/{expected_workflow_path}@{expected_ref}"
        );
    }

    let detail = if last_reason.is_empty() {
        String::new()
    } else {
        format!(" ({last_reason})")
    };
    Err(format!(
        "Отказано: не найдена криптографически подтверждённая аттестация Sigstore для {expected_repo}/{expected_workflow_path}@{expected_ref}{detail}"
    ))
}

/// Полная криптографическая проверка GitHub Build Provenance Attestation против
/// встроенного доверенного корня Sigstore Production (`SIGSTORE_PRODUCTION_TRUSTED_ROOT`).
/// Проверяет цепочку сертификатов Fulcio, SCT, доказательство включения Rekor (Merkle + checkpoint + SET),
/// подпись DSSE, SHA-256, имя установщика, репозиторий `Miha876/Nox`, официальный workflow и релизный тег.
pub fn verify_github_attestation_response(
    http_status: u16,
    body: &str,
    expected_sha256: &str,
    expected_tag: &str,
    expected_filename: &str,
) -> Result<(), String> {
    let expected_ref = expected_release_ref(expected_tag, expected_filename)?;
    ensure_crypto_provider_installed();
    let trusted_root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT)
        .map_err(|e| format!("Не удалось загрузить доверенный корень Sigstore: {e}"))?;
    verify_github_attestation_response_with_root(
        http_status,
        body,
        expected_sha256,
        &expected_ref,
        expected_filename,
        EXPECTED_WORKFLOW_REPOSITORY,
        EXPECTED_WORKFLOW_PATH,
        &trusted_root,
    )
}

fn verify_github_attestation_remote(
    curl_exe: &Path,
    user_agent: &str,
    sha256_hex: &str,
    expected_tag: &str,
    expected_filename: &str,
) -> Result<(), String> {
    let url = format!("{GITHUB_ATTESTATIONS_API_PREFIX}{sha256_hex}");
    let args = [
        "-q",
        "-s",
        "-S",
        "--tlsv1.2",
        "--proto",
        "=https",
        "--connect-timeout",
        "10",
        "--max-time",
        "20",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "X-GitHub-Api-Version: 2022-11-28",
        "-A",
        user_agent,
        "-w",
        "\n%{http_code}",
        &url,
    ];
    let out = run_command_with_timeout(curl_exe, &args, DOWNLOAD_ATTESTATION_HARD_TIMEOUT, None)
        .map_err(|e| format!("Не удалось запросить аттестацию происхождения сборки: {e:?}"))?;
    if out.exit_code != Some(0) {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!(
                "Ошибка запроса аттестации происхождения (код {:?})",
                out.exit_code
            )
        } else {
            format!("Ошибка запроса аттестации происхождения: {err}")
        });
    }
    let (status, body) = split_curl_body_and_status(&out.stdout)
        .ok_or_else(|| "Не удалось разобрать HTTP-код ответа аттестации GitHub".to_string())?;
    verify_github_attestation_response(status, &body, sha256_hex, expected_tag, expected_filename)
}

/// Скачивает официальный установщик Nox и `SHA256SUMS.txt` с GitHub Releases
/// в уникальный защищённый staging-каталог рядом с `Nox.exe`, проверяет отсутствие
/// ссылок/reparse points, лимит размера, SHA-256 (по `SHA256SUMS.txt` и GitHub API digest),
/// независимую аттестацию GitHub Build Provenance и запускает установщик.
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
        "--max-filesize",
        "65536",
        "-A",
        &user_agent,
        sums_url,
    ];
    let sums_out =
        run_command_with_timeout(&curl_exe, &sums_args, DOWNLOAD_SUMS_HARD_TIMEOUT, None)
            .map_err(|e| format!("Не удалось загрузить SHA256SUMS.txt: {e:?}"))?;
    if sums_out.exit_code != Some(0) {
        let err = String::from_utf8_lossy(&sums_out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!(
                "Ошибка загрузки SHA256SUMS.txt (код {:?})",
                sums_out.exit_code
            )
        } else {
            format!("Ошибка загрузки SHA256SUMS.txt: {err}")
        });
    }
    let sums_text = String::from_utf8_lossy(&sums_out.stdout);
    let expected_sha = parse_sha256_for_filename(&sums_text, filename)
        .ok_or_else(|| format!("В SHA256SUMS.txt не найдена корректная сумма для {filename}"))?;

    if let Some(api_sha) = info.installer_api_sha256.as_deref() {
        if !api_sha.eq_ignore_ascii_case(&expected_sha) {
            return Err(format!(
                "Отказано: расхождение SHA-256 между SHA256SUMS.txt ({expected_sha}) и GitHub API ({api_sha})"
            ));
        }
    }

    // 2. Готовим защищённый уникальный staging-каталог (не %TEMP%!)
    let update_root = resolve_trusted_update_root()?;
    let mut stage_guard = prepare_exclusive_staging_dir(&update_root, &info.tag_name)?;
    let part_path = stage_guard.path().join(format!("{filename}.part"));
    let final_path = stage_guard.path().join(filename);

    create_exclusive_placeholder_file(&part_path)?;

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
        "--max-filesize",
        MAX_INSTALLER_BYTES_STR,
        "-A",
        &user_agent,
        "-o",
        &part_str,
        installer_url,
    ];
    let dl_out =
        run_command_with_timeout(&curl_exe, &dl_args, DOWNLOAD_INSTALLER_HARD_TIMEOUT, None)
            .map_err(|e| format!("Не удалось скачать установщик: {e:?}"))?;
    if dl_out.exit_code != Some(0) {
        let err = String::from_utf8_lossy(&dl_out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Ошибка скачивания установщика (код {:?})", dl_out.exit_code)
        } else {
            format!("Ошибка скачивания установщика: {err}")
        });
    }

    // 3. Проверяем атрибуты, лимит размера и SHA-256
    validate_downloaded_installer_file(&part_path)?;
    let actual_sha = compute_file_sha256(&part_path)?;
    if actual_sha != expected_sha {
        return Err(format!(
            "Несовпадение SHA-256 установщика (ожидался {expected_sha}, получен {actual_sha})"
        ));
    }

    // 4. Независимая криптографическая проверка GitHub Build Provenance Attestation (Sigstore)
    verify_github_attestation_remote(
        &curl_exe,
        &user_agent,
        &actual_sha,
        &info.tag_name,
        filename,
    )?;

    // 5. Эксклюзивно фиксируем итоговое имя файла и перепроверяем целостность прямо перед запуском
    if fs::symlink_metadata(&final_path).is_ok() {
        return Err(format!(
            "Отказано: целевой файл установщика уже существует: {}",
            final_path.display()
        ));
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Не удалось подготовить файл установщика: {e}"))?;

    validate_downloaded_installer_file(&final_path)?;
    let prelaunch_sha = compute_file_sha256(&final_path)?;
    if prelaunch_sha != actual_sha {
        return Err("Отказано: файл установщика изменился перед запуском".to_string());
    }

    Command::new(&final_path).spawn().map_err(|e| {
        format!(
            "Не удалось запустить установщик {}: {e}",
            final_path.display()
        )
    })?;

    // Установщик запущен — оставляем staging-каталог на время работы Inno Setup (очистится как устаревший позже).
    stage_guard.disarm();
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
        assert_eq!(
            evaluate_release_response("0.2.0", 200, draft_flag),
            Ok(None)
        );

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
        assert_eq!(
            info.installer_filename.as_deref(),
            Some("Nox-Setup-0.2.5-x64.exe")
        );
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
        let text = format!("# comment\n{valid_hash}  Nox-Setup-0.2.5-x64.exe\n1234  other.exe\n");
        assert_eq!(
            parse_sha256_for_filename(&text, "Nox-Setup-0.2.5-x64.exe"),
            Some(valid_hash.to_ascii_lowercase())
        );
        assert!(parse_sha256_for_filename(&text, "Nox-Setup-0.2.4-x64.exe").is_none());
        assert!(parse_sha256_for_filename(
            "not-a-hash  Nox-Setup-0.2.5-x64.exe",
            "Nox-Setup-0.2.5-x64.exe"
        )
        .is_none());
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

    fn encode_base64_for_test(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(TABLE[(n & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn exclusive_staging_rejects_existing_dir_and_files() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("nox_updater_stage_test_{nanos}"));
        fs::create_dir_all(&root).expect("mkdir");

        let exact = root.join("stage-existing");
        {
            let guard = create_exclusive_staging_dir_exact(&exact).expect("create first");
            assert!(guard.path().is_dir());
            assert!(
                create_exclusive_staging_dir_exact(&exact).is_err(),
                "must reject already existing staging path"
            );
            let file_path = guard.path().join("Nox-Setup-0.2.7-x64.exe.part");
            create_exclusive_placeholder_file(&file_path).expect("create exclusive file");
            assert!(
                create_exclusive_placeholder_file(&file_path).is_err(),
                "must reject already existing download file"
            );
        }
        assert!(
            !exact.exists(),
            "RAII guard must remove staging dir on drop"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn staging_rejects_windows_junction_reparse_point() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("nox_updater_junction_test_{nanos}"));
        let target = root.join("real_target");
        let junction = root.join("fake_updates");
        fs::create_dir_all(&target).expect("mkdir target");

        let mk = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .expect("run mklink");
        if mk.status.success() {
            assert!(
                validate_no_reparse_in_tree(&junction).is_err(),
                "junction must be rejected as reparse point"
            );
            assert!(
                prepare_exclusive_staging_dir(&junction, "v0.2.7").is_err(),
                "staging under junction must be rejected"
            );
            let _ = Command::new("cmd.exe")
                .args(["/C", "rmdir", &junction.to_string_lossy()])
                .output();
        }
        let _ = fs::remove_dir_all(&root);
    }

    const REAL_V027_ATTESTATION_JSON: &str = include_str!("testdata/v027_attestation.json");
    const REAL_V027_INSTALLER_SHA256: &str =
        "013e598bfe657f35092d97b413fc4a0811c8570d565d9ba400444cfaba350dfb";
    const REAL_V027_FILENAME: &str = "Nox-Setup-0.2.7-x64.exe";
    const REAL_V027_REF: &str = "refs/heads/main";

    fn decode_base64_for_test(input: &str) -> Vec<u8> {
        fn val(b: u8) -> u8 {
            match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => panic!("invalid base64 char {b}"),
            }
        }
        let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        let mut out = Vec::new();
        for chunk in cleaned.chunks_exact(4) {
            let a = val(chunk[0]);
            let b = val(chunk[1]);
            let pad_c = chunk[2] == b'=';
            let pad_d = chunk[3] == b'=';
            let c = if pad_c { 0 } else { val(chunk[2]) };
            let d = if pad_d { 0 } else { val(chunk[3]) };
            out.push((a << 2) | (b >> 4));
            if !pad_c {
                out.push((b << 4) | (c >> 2));
            }
            if !pad_d {
                out.push((c << 6) | d);
            }
        }
        out
    }

    fn flip_base64_byte(input: &str, index: usize) -> String {
        let mut bytes = decode_base64_for_test(input);
        bytes[index] ^= 0x01;
        encode_base64_for_test(&bytes)
    }

    fn prod_root() -> TrustedRoot {
        TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).expect("prod trusted root")
    }

    #[test]
    fn verifies_real_sigstore_production_attestation_cryptographically() {
        let res = verify_github_attestation_response_with_root(
            200,
            REAL_V027_ATTESTATION_JSON,
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        );
        assert!(
            res.is_ok(),
            "real v0.2.7 Sigstore bundle must verify: {res:?}"
        );
    }

    #[test]
    fn rejects_branch_attestation_when_release_tag_is_required() {
        // Реальная аттестация v0.2.7 подписана под refs/heads/main (workflow_dispatch),
        // поэтому строгая проверка под релизный тег refs/tags/v0.2.7 обязана её отклонить.
        let res = verify_github_attestation_response(
            200,
            REAL_V027_ATTESTATION_JSON,
            REAL_V027_INSTALLER_SHA256,
            "v0.2.7",
            REAL_V027_FILENAME,
        );
        assert!(res.is_err(), "branch ref must not satisfy refs/tags/v0.2.7");
    }

    #[test]
    fn rejects_tampered_dsse_signature() {
        let mut root: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let sig = root["attestations"][0]["bundle"]["dsseEnvelope"]["signatures"][0]["sig"]
            .as_str()
            .expect("sig")
            .to_string();
        let tampered = flip_base64_byte(&sig, 10);
        root["attestations"][0]["bundle"]["dsseEnvelope"]["signatures"][0]["sig"] =
            serde_json::Value::String(tampered);

        let res = verify_github_attestation_response_with_root(
            200,
            &root.to_string(),
            REAL_V027_ATTESTATION_JSON_SHA256_ALIAS,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        );
        assert!(res.is_err(), "tampered DSSE signature must fail");
    }

    const REAL_V027_ATTESTATION_JSON_SHA256_ALIAS: &str = REAL_V027_INSTALLER_SHA256;

    #[test]
    fn rejects_tampered_dsse_payload() {
        let mut root: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let payload = root["attestations"][0]["bundle"]["dsseEnvelope"]["payload"]
            .as_str()
            .expect("payload");
        let mut bytes = decode_base64_for_test(payload);
        bytes.push(b' ');
        root["attestations"][0]["bundle"]["dsseEnvelope"]["payload"] =
            serde_json::Value::String(encode_base64_for_test(&bytes));

        let res = verify_github_attestation_response_with_root(
            200,
            &root.to_string(),
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        );
        assert!(res.is_err(), "tampered DSSE payload must fail");
    }

    #[test]
    fn rejects_tampered_rekor_tlog_proof_and_checkpoint() {
        // 1. Повреждённый SET (signedEntryTimestamp)
        let mut root_set: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let set_b64 = root_set["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"]
            [0]["inclusionPromise"]["signedEntryTimestamp"]
            .as_str()
            .expect("SET")
            .to_string();
        root_set["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"][0]
            ["inclusionPromise"]["signedEntryTimestamp"] =
            serde_json::Value::String(flip_base64_byte(&set_b64, 8));
        assert!(
            verify_github_attestation_response_with_root(
                200,
                &root_set.to_string(),
                REAL_V027_INSTALLER_SHA256,
                REAL_V027_REF,
                REAL_V027_FILENAME,
                EXPECTED_WORKFLOW_REPOSITORY,
                EXPECTED_WORKFLOW_PATH,
                &prod_root(),
            )
            .is_err(),
            "tampered Rekor SET must fail"
        );

        // 2. Повреждённый Merkle hash в inclusionProof
        let mut root_proof: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let h0 = root_proof["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"][0]
            ["inclusionProof"]["hashes"][0]
            .as_str()
            .expect("hash0")
            .to_string();
        root_proof["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"][0]
            ["inclusionProof"]["hashes"][0] = serde_json::Value::String(flip_base64_byte(&h0, 0));
        assert!(
            verify_github_attestation_response_with_root(
                200,
                &root_proof.to_string(),
                REAL_V027_INSTALLER_SHA256,
                REAL_V027_REF,
                REAL_V027_FILENAME,
                EXPECTED_WORKFLOW_REPOSITORY,
                EXPECTED_WORKFLOW_PATH,
                &prod_root(),
            )
            .is_err(),
            "tampered Rekor Merkle proof must fail"
        );

        // 3. Повреждённая подпись checkpoint
        let mut root_cp: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let env = root_cp["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"][0]
            ["inclusionProof"]["checkpoint"]["envelope"]
            .as_str()
            .expect("checkpoint envelope")
            .to_string();
        let mutated = env.replacen('A', "B", 1);
        root_cp["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"][0]
            ["inclusionProof"]["checkpoint"]["envelope"] = serde_json::Value::String(mutated);
        assert!(
            verify_github_attestation_response_with_root(
                200,
                &root_cp.to_string(),
                REAL_V027_INSTALLER_SHA256,
                REAL_V027_REF,
                REAL_V027_FILENAME,
                EXPECTED_WORKFLOW_REPOSITORY,
                EXPECTED_WORKFLOW_PATH,
                &prod_root(),
            )
            .is_err(),
            "tampered Rekor checkpoint must fail"
        );
    }

    #[test]
    fn rejects_tampered_certificate_and_untrusted_root() {
        let mut root_cert: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        let cert_b64 = root_cert["attestations"][0]["bundle"]["verificationMaterial"]
            ["certificate"]["rawBytes"]
            .as_str()
            .expect("cert")
            .to_string();
        root_cert["attestations"][0]["bundle"]["verificationMaterial"]["certificate"]["rawBytes"] =
            serde_json::Value::String(flip_base64_byte(&cert_b64, 30));
        assert!(
            verify_github_attestation_response_with_root(
                200,
                &root_cert.to_string(),
                REAL_V027_INSTALLER_SHA256,
                REAL_V027_REF,
                REAL_V027_FILENAME,
                EXPECTED_WORKFLOW_REPOSITORY,
                EXPECTED_WORKFLOW_PATH,
                &prod_root(),
            )
            .is_err(),
            "tampered certificate must fail"
        );

        let staging_root =
            TrustedRoot::from_json(sigstore_trust_root::SIGSTORE_STAGING_TRUSTED_ROOT)
                .expect("staging root");
        assert!(
            verify_github_attestation_response_with_root(
                200,
                REAL_V027_ATTESTATION_JSON,
                REAL_V027_INSTALLER_SHA256,
                REAL_V027_REF,
                REAL_V027_FILENAME,
                EXPECTED_WORKFLOW_REPOSITORY,
                EXPECTED_WORKFLOW_PATH,
                &staging_root,
            )
            .is_err(),
            "production attestation must fail under staging/untrusted root"
        );
    }

    #[test]
    fn rejects_unsigned_or_forged_json_only_attestation() {
        // 1. Удалённые подписи
        let mut no_sig: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        no_sig["attestations"][0]["bundle"]["dsseEnvelope"]["signatures"] = serde_json::json!([]);
        assert!(verify_github_attestation_response_with_root(
            200,
            &no_sig.to_string(),
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());

        // 2. Удалённый сертификат
        let mut no_cert: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        no_cert["attestations"][0]["bundle"]["verificationMaterial"]
            .as_object_mut()
            .expect("obj")
            .remove("certificate");
        assert!(verify_github_attestation_response_with_root(
            200,
            &no_cert.to_string(),
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());

        // 3. Удалённый tlogEntries (Rekor)
        let mut no_tlog: serde_json::Value =
            serde_json::from_str(REAL_V027_ATTESTATION_JSON).expect("parse fixture");
        no_tlog["attestations"][0]["bundle"]["verificationMaterial"]["tlogEntries"] =
            serde_json::json!([]);
        assert!(verify_github_attestation_response_with_root(
            200,
            &no_tlog.to_string(),
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());

        // 4. Поддельный неподписанный JSON, который проходил старую JSON-проверку v0.2.7
        let stmt = serde_json::json!({
            "_type": "https://in-toto.io/Statement/v1",
            "subject": [{
                "name": REAL_V027_FILENAME,
                "digest": { "sha256": REAL_V027_INSTALLER_SHA256 }
            }],
            "predicateType": "https://slsa.dev/provenance/v1",
            "predicate": {
                "buildDefinition": {
                    "externalParameters": {
                        "workflow": {
                            "repository": EXPECTED_WORKFLOW_REPOSITORY,
                            "path": EXPECTED_WORKFLOW_PATH,
                            "ref": "refs/tags/v0.2.7"
                        }
                    }
                }
            }
        });
        let forged = serde_json::json!({
            "attestations": [{
                "bundle": {
                    "dsseEnvelope": {
                        "payloadType": "application/vnd.in-toto+json",
                        "payload": encode_base64_for_test(stmt.to_string().as_bytes())
                    }
                }
            }]
        })
        .to_string();
        assert!(verify_github_attestation_response(
            200,
            &forged,
            REAL_V027_INSTALLER_SHA256,
            "v0.2.7",
            REAL_V027_FILENAME,
        )
        .is_err());
    }

    #[test]
    fn rejects_mismatched_sha256_and_wrong_filename() {
        let wrong_sha = "1111111111111111111111111111111111111111111111111111111111111111";
        assert!(verify_github_attestation_response_with_root(
            200,
            REAL_V027_ATTESTATION_JSON,
            wrong_sha,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());

        assert!(verify_github_attestation_response_with_root(
            200,
            REAL_V027_ATTESTATION_JSON,
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            "Nox-Setup-0.2.8-x64.exe",
            EXPECTED_WORKFLOW_REPOSITORY,
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());
    }

    #[test]
    fn rejects_foreign_repository_and_foreign_workflow_policy() {
        assert!(verify_github_attestation_response_with_root(
            200,
            REAL_V027_ATTESTATION_JSON,
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            "https://github.com/evil/Nox",
            EXPECTED_WORKFLOW_PATH,
            &prod_root(),
        )
        .is_err());

        assert!(verify_github_attestation_response_with_root(
            200,
            REAL_V027_ATTESTATION_JSON,
            REAL_V027_INSTALLER_SHA256,
            REAL_V027_REF,
            REAL_V027_FILENAME,
            EXPECTED_WORKFLOW_REPOSITORY,
            ".github/workflows/evil.yml",
            &prod_root(),
        )
        .is_err());
    }

    #[test]
    fn rejects_missing_or_invalid_release_tags_and_404() {
        assert!(verify_github_attestation_response(
            404,
            "{}",
            REAL_V027_INSTALLER_SHA256,
            "v0.2.7",
            REAL_V027_FILENAME,
        )
        .is_err());
        assert!(verify_github_attestation_response(
            200,
            r#"{"attestations":[]}"#,
            REAL_V027_INSTALLER_SHA256,
            "v0.2.7",
            REAL_V027_FILENAME,
        )
        .is_err());
        assert!(verify_github_attestation_response(
            200,
            "not json",
            REAL_V027_INSTALLER_SHA256,
            "v0.2.7",
            REAL_V027_FILENAME,
        )
        .is_err());

        for bad_tag in ["main", "0.2.7", "v0.2.7-rc.1", "v0.2.8", "v0.2.7/evil"] {
            assert!(
                verify_github_attestation_response(
                    200,
                    REAL_V027_ATTESTATION_JSON,
                    REAL_V027_INSTALLER_SHA256,
                    bad_tag,
                    REAL_V027_FILENAME,
                )
                .is_err(),
                "bad tag {bad_tag} must be rejected"
            );
        }
    }

    #[test]
    fn parses_asset_api_sha256_digest() {
        let sha = "65b4e6323bc9aa7892dfb88ce970b7bedbb7e728507281ffae122757404dd2a3";
        let release_json = format!(
            r#"{{
                "tag_name": "v0.2.7",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {{
                        "name": "Nox-Setup-0.2.7-x64.exe",
                        "browser_download_url": "https://github.com/Miha876/Nox/releases/download/v0.2.7/Nox-Setup-0.2.7-x64.exe",
                        "digest": "sha256:{}"
                    }},
                    {{
                        "name": "SHA256SUMS.txt",
                        "browser_download_url": "https://github.com/Miha876/Nox/releases/download/v0.2.7/SHA256SUMS.txt"
                    }}
                ]
            }}"#,
            sha.to_ascii_uppercase()
        );
        let info = evaluate_release_response("0.2.6", 200, &release_json)
            .expect("ok")
            .expect("update found");
        assert_eq!(info.installer_api_sha256.as_deref(), Some(sha));
    }

    #[test]
    fn rejects_empty_downloaded_installer_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("nox_updater_empty_{nanos}.part"));
        fs::write(&path, b"").expect("write empty");
        assert!(validate_downloaded_installer_file(&path).is_err());
        fs::write(&path, b"MZ-dummy").expect("write non-empty");
        assert_eq!(validate_downloaded_installer_file(&path).expect("ok"), 8);
        let _ = fs::remove_file(&path);
    }
}
