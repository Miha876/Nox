use std::env;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

const NOX_DIR_NAME: &str = "Nox";
const WEBVIEW_PARENT_NAME: &str = "io.github.miha876.nox";
const WEBVIEW_DIR_NAME: &str = "EBWebView";
const WEBVIEW_RETRY_ATTEMPTS: usize = 24;
const WEBVIEW_RETRY_DELAY: Duration = Duration::from_millis(250);

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod win_api {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // FOLDERID_LocalAppData: {F1B32785-6FBA-4FCF-9D55-7B8E7F157091}
    const FOLDERID_LOCAL_APP_DATA: Guid = Guid {
        data1: 0xF1B3_2785,
        data2: 0x6FBA,
        data3: 0x4FCF,
        data4: [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91],
    };
    const KF_FLAG_DONT_VERIFY: u32 = 0x0000_4000;

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: *mut c_void,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    struct CoTaskMemGuard(*mut u16);

    impl Drop for CoTaskMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `SHGetKnownFolderPath` using the COM allocator.
                unsafe { CoTaskMemFree(self.0.cast()) };
            }
        }
    }

    pub(crate) fn local_app_data() -> Result<PathBuf, String> {
        let mut raw_ptr: *mut u16 = ptr::null_mut();
        // SAFETY: `FOLDERID_LOCAL_APP_DATA` is valid, `h_token` is null for the current user,
        // and `raw_ptr` receives a CoTaskMem-allocated NUL-terminated UTF-16 string on success.
        let hr = unsafe {
            SHGetKnownFolderPath(
                &FOLDERID_LOCAL_APP_DATA,
                KF_FLAG_DONT_VERIFY,
                ptr::null_mut(),
                &mut raw_ptr,
            )
        };
        let _guard = CoTaskMemGuard(raw_ptr);
        if hr < 0 || raw_ptr.is_null() {
            return Err(format!(
                "SHGetKnownFolderPath(LocalAppData) failed: HRESULT 0x{:08X}",
                hr as u32
            ));
        }

        // SAFETY: On success (`hr >= 0`), Windows guarantees `raw_ptr` points to a valid
        // NUL-terminated UTF-16 path string until freed by `CoTaskMemFree`.
        let wide = unsafe {
            let mut len = 0usize;
            while *raw_ptr.add(len) != 0 {
                len += 1;
            }
            std::slice::from_raw_parts(raw_ptr, len)
        };
        if wide.is_empty() {
            return Err("SHGetKnownFolderPath(LocalAppData) returned empty path".to_string());
        }
        Ok(PathBuf::from(OsString::from_wide(wide)))
    }
}

#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
mod win_api {
    use std::path::PathBuf;

    pub(crate) fn local_app_data() -> Result<PathBuf, String> {
        Err("nox-cleanup is only supported on Windows".to_string())
    }
}

#[cfg(windows)]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || meta.file_type().is_symlink()
}

#[cfg(not(windows))]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn is_dir_not_empty(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        const ERROR_DIR_NOT_EMPTY: i32 = 145;
        err.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY)
    }
    #[cfg(not(windows))]
    {
        err.raw_os_error() == Some(39) || err.raw_os_error() == Some(66)
    }
}

fn is_retryable_busy(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        const ERROR_LOCK_VIOLATION: i32 = 33;
        const ERROR_DIR_NOT_EMPTY: i32 = 145;
        matches!(
            err.raw_os_error(),
            Some(
                ERROR_ACCESS_DENIED
                    | ERROR_SHARING_VIOLATION
                    | ERROR_LOCK_VIOLATION
                    | ERROR_DIR_NOT_EMPTY
            )
        )
    }
    #[cfg(not(windows))]
    {
        err.kind() == io::ErrorKind::PermissionDenied
    }
}

fn is_allowed_settings_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "settings.json"
        || lower == "settings.json.tmp"
        || lower == "ipset-exclude.txt"
        || lower == "ipset-exclude.txt.tmp"
    {
        return true;
    }
    let rest = match lower
        .strip_prefix("settings.json.")
        .or_else(|| lower.strip_prefix("ipset-exclude.txt."))
    {
        Some(v) => v,
        None => return false,
    };
    let middle = match rest.strip_suffix(".tmp") {
        Some(v) => v,
        None => return false,
    };
    let mut parts = middle.split('.');
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), None, _) => is_digits(a) && is_digits(b),
        (Some(a), Some(b), Some(c), None) => is_digits(a) && is_digits(b) && is_digits(c),
        _ => false,
    }
}

/// Checks every path component top-down to ensure no ancestor or target directory is a reparse point.
/// Returns `Ok(false)` if `path` (or a non-reparse parent) does not exist.
fn verify_dir_chain_no_reparse(path: &Path) -> Result<bool, String> {
    if !path.is_absolute() {
        return Err(format!("path is not absolute: {}", path.display()));
    }
    let mut current = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {
                current.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!("path contains parent traversal: {}", path.display()));
            }
            Component::Normal(part) => {
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        if is_reparse_point(&meta) {
                            return Err(format!("reparse point detected: {}", current.display()));
                        }
                        if !meta.is_dir() {
                            return Err(format!(
                                "expected directory, found non-directory: {}",
                                current.display()
                            ));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                    Err(e) => return Err(format!("failed to inspect {}: {}", current.display(), e)),
                }
            }
        }
    }
    Ok(true)
}

fn check_real_dir(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_reparse_point(&meta) {
                return Err(format!("refusing to traverse reparse point: {}", path.display()));
            }
            if !meta.is_dir() {
                return Err(format!("expected directory: {}", path.display()));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("failed to inspect {}: {}", path.display(), e)),
    }
}

fn remove_empty_dir_if_present(dir: &Path) -> Result<(), String> {
    if !check_real_dir(dir)? {
        return Ok(());
    }
    match fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound || is_dir_not_empty(&e) => Ok(()),
        Err(e) => Err(format!("failed to remove empty directory {}: {}", dir.display(), e)),
    }
}

fn remove_regular_file_with_retry(
    path: &Path,
    retry_attempts: usize,
    retry_delay: Duration,
) -> Result<(), String> {
    let attempts = retry_attempts.max(1);
    for attempt in 0..attempts {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if is_reparse_point(&meta) {
                    return Err(format!("refusing to delete reparse point: {}", path.display()));
                }
                if !meta.is_file() {
                    return Err(format!("expected regular file: {}", path.display()));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("failed to inspect {}: {}", path.display(), e)),
        }

        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if is_retryable_busy(&e) && attempt + 1 < attempts => {
                thread::sleep(retry_delay);
            }
            Err(e) => return Err(format!("failed to remove {}: {}", path.display(), e)),
        }
    }
    Err(format!("file remains after retries: {}", path.display()))
}

fn clean_nox_settings(
    nox_dir: &Path,
    retry_attempts: usize,
    retry_delay: Duration,
    errors: &mut Vec<String>,
) {
    match check_real_dir(nox_dir) {
        Ok(false) => return,
        Ok(true) => {}
        Err(e) => {
            errors.push(e);
            return;
        }
    }

    let entries = match fs::read_dir(nox_dir) {
        Ok(rd) => rd,
        Err(e) => {
            errors.push(format!("failed to read {}: {}", nox_dir.display(), e));
            return;
        }
    };

    let file_attempts = retry_attempts.min(8).max(1);
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("failed to read entry in {}: {}", nox_dir.display(), e));
                continue;
            }
        };
        let file_name = entry.file_name();
        let name_str = match file_name.to_str() {
            Some(s) => s,
            None => continue,
        };
        if !is_allowed_settings_filename(name_str) {
            continue;
        }
        let target = nox_dir.join(&file_name);
        if let Err(e) = remove_regular_file_with_retry(&target, file_attempts, retry_delay) {
            errors.push(e);
        }
    }

    if let Ok(rd) = fs::read_dir(nox_dir) {
        for entry in rd.flatten() {
            let file_name = entry.file_name();
            if let Some(name_str) = file_name.to_str() {
                if is_allowed_settings_filename(name_str) {
                    let leftover = nox_dir.join(&file_name);
                    let msg = format!("leftover settings file remains: {}", leftover.display());
                    if !errors.iter().any(|e| e.contains(&leftover.display().to_string())) {
                        errors.push(msg);
                    }
                }
            }
        }
    }

    if let Err(e) = remove_empty_dir_if_present(nox_dir) {
        errors.push(e);
    }
}

fn clean_webview(
    app_dir: &Path,
    retry_attempts: usize,
    retry_delay: Duration,
    errors: &mut Vec<String>,
) {
    match check_real_dir(app_dir) {
        Ok(false) => return,
        Ok(true) => {}
        Err(e) => {
            errors.push(e);
            return;
        }
    }

    let webview_dir = app_dir.join(WEBVIEW_DIR_NAME);
    let attempts = retry_attempts.max(1);
    let mut had_webview_err = false;

    for attempt in 0..attempts {
        if let Err(e) = check_real_dir(app_dir) {
            errors.push(e);
            had_webview_err = true;
            break;
        }
        match check_real_dir(&webview_dir) {
            Ok(false) => break,
            Ok(true) => {}
            Err(e) => {
                errors.push(e);
                had_webview_err = true;
                break;
            }
        }

        match fs::remove_dir_all(&webview_dir) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) if is_retryable_busy(&e) && attempt + 1 < attempts => {
                thread::sleep(retry_delay);
            }
            Err(e) => {
                errors.push(format!("failed to remove {}: {}", webview_dir.display(), e));
                had_webview_err = true;
                break;
            }
        }
    }

    match fs::symlink_metadata(&webview_dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Err(e) = remove_empty_dir_if_present(app_dir) {
                errors.push(e);
            }
        }
        Ok(_) => {
            if !had_webview_err {
                errors.push(format!("leftover WebView directory remains: {}", webview_dir.display()));
            }
        }
        Err(e) => {
            errors.push(format!("failed to verify removal of {}: {}", webview_dir.display(), e));
        }
    }
}

fn clean_local_app_data_with_retry(
    local_app_data: &Path,
    retry_attempts: usize,
    retry_delay: Duration,
) -> Result<(), Vec<String>> {
    match verify_dir_chain_no_reparse(local_app_data) {
        Ok(false) => return Ok(()),
        Ok(true) => {}
        Err(e) => return Err(vec![e]),
    }

    let mut errors = Vec::new();
    clean_nox_settings(
        &local_app_data.join(NOX_DIR_NAME),
        retry_attempts,
        retry_delay,
        &mut errors,
    );
    clean_webview(
        &local_app_data.join(WEBVIEW_PARENT_NAME),
        retry_attempts,
        retry_delay,
        &mut errors,
    );

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn clean_local_app_data(local_app_data: &Path) -> Result<(), Vec<String>> {
    clean_local_app_data_with_retry(local_app_data, WEBVIEW_RETRY_ATTEMPTS, WEBVIEW_RETRY_DELAY)
}

fn main() {
    if env::args_os().nth(1).is_some() {
        eprintln!("nox-cleanup: arguments are not accepted");
        process::exit(2);
    }

    let local_app_data = match win_api::local_app_data() {
        Ok(path) => path,
        Err(e) => {
            eprintln!("nox-cleanup: {}", e);
            process::exit(1);
        }
    };

    if let Err(errors) = clean_local_app_data(&local_app_data) {
        for err in errors {
            eprintln!("nox-cleanup: {}", err);
        }
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!(
                "nox_cleanup_test_{}_{}_{}",
                label,
                process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self { path: dir }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn filename_filter_matches_only_expected_patterns() {
        assert!(is_allowed_settings_filename("settings.json"));
        assert!(is_allowed_settings_filename("SETTINGS.JSON"));
        assert!(is_allowed_settings_filename("settings.json.tmp"));
        assert!(is_allowed_settings_filename("settings.json.1234.567890.tmp"));
        assert!(is_allowed_settings_filename("settings.json.123.456.789.tmp"));
        assert!(is_allowed_settings_filename("settings.json.0.0.TMP"));
        assert!(is_allowed_settings_filename("ipset-exclude.txt"));
        assert!(is_allowed_settings_filename("ipset-exclude.txt.tmp"));
        assert!(is_allowed_settings_filename("ipset-exclude.txt.123.456.789.tmp"));

        assert!(!is_allowed_settings_filename("settings.json.bak"));
        assert!(!is_allowed_settings_filename("settings.json.123.tmp"));
        assert!(!is_allowed_settings_filename("settings.json.123.456.789.0.tmp"));
        assert!(!is_allowed_settings_filename("settings.json..456.tmp"));
        assert!(!is_allowed_settings_filename("settings.json.123..tmp"));
        assert!(!is_allowed_settings_filename("settings.json.123..789.tmp"));
        assert!(!is_allowed_settings_filename("settings.json.12a.456.tmp"));
        assert!(!is_allowed_settings_filename("settings.json.123.456.78a.tmp"));
        assert!(!is_allowed_settings_filename("other.json"));
        assert!(!is_allowed_settings_filename("my_settings.json"));
    }

    #[test]
    fn cleans_settings_temp_and_webview_while_preserving_foreign_files() {
        let tmp = TempDir::new("foreign");
        let nox_dir = tmp.path.join(NOX_DIR_NAME);
        let nox_sub = nox_dir.join("user_sub");
        let wv_parent = tmp.path.join(WEBVIEW_PARENT_NAME);
        let wv_cache = wv_parent.join(WEBVIEW_DIR_NAME).join("Default").join("Cache");

        fs::create_dir_all(&nox_sub).unwrap();
        fs::create_dir_all(&wv_cache).unwrap();

        // Allowed targets to remove
        fs::write(nox_dir.join("settings.json"), b"{}").unwrap();
        fs::write(nox_dir.join("settings.json.tmp"), b"{}").unwrap();
        fs::write(nox_dir.join("settings.json.1234.987654.tmp"), b"{}").unwrap();
        fs::write(nox_dir.join("settings.json.123.456.789.tmp"), b"{}").unwrap();
        fs::write(nox_dir.join("settings.json.0.1.tmp"), b"{}").unwrap();
        fs::write(wv_cache.join("data_0"), b"cache").unwrap();

        // Foreign files that MUST remain untouched
        let foreign_files = [
            nox_dir.join("notes.txt"),
            nox_dir.join("settings.json.bak"),
            nox_dir.join("settings.json.42.tmp"),
            nox_dir.join("settings.json.abc.42.tmp"),
            nox_sub.join("keep.dat"),
            wv_parent.join("foreign.txt"),
        ];
        for f in &foreign_files {
            fs::write(f, b"keep").unwrap();
        }

        clean_local_app_data_with_retry(&tmp.path, 2, Duration::from_millis(10))
            .expect("cleanup with foreign files should succeed");

        assert!(!nox_dir.join("settings.json").exists());
        assert!(!nox_dir.join("settings.json.tmp").exists());
        assert!(!nox_dir.join("settings.json.1234.987654.tmp").exists());
        assert!(!nox_dir.join("settings.json.123.456.789.tmp").exists());
        assert!(!nox_dir.join("settings.json.0.1.tmp").exists());
        assert!(!wv_parent.join(WEBVIEW_DIR_NAME).exists());

        for f in &foreign_files {
            assert!(f.exists(), "foreign file must be preserved: {}", f.display());
        }
        assert!(nox_dir.exists());
        assert!(wv_parent.exists());
    }

    #[test]
    fn removes_empty_parents_and_supports_repeat_cleanup() {
        let tmp = TempDir::new("repeat");
        let nox_dir = tmp.path.join(NOX_DIR_NAME);
        let wv_parent = tmp.path.join(WEBVIEW_PARENT_NAME);
        let wv_dir = wv_parent.join(WEBVIEW_DIR_NAME);

        fs::create_dir_all(&nox_dir).unwrap();
        fs::create_dir_all(&wv_dir).unwrap();
        fs::write(nox_dir.join("settings.json"), b"{}").unwrap();
        fs::write(nox_dir.join("settings.json.11.22.tmp"), b"{}").unwrap();
        fs::write(wv_dir.join("state.bin"), b"data").unwrap();

        clean_local_app_data(&tmp.path).expect("first cleanup should succeed");
        assert!(!nox_dir.exists(), "empty Nox dir should be removed");
        assert!(!wv_parent.exists(), "empty WebView parent should be removed");

        clean_local_app_data(&tmp.path).expect("repeat cleanup should be idempotent");
    }

    #[test]
    fn returns_error_when_target_settings_entry_is_not_removable_file() {
        let tmp = TempDir::new("leftover_dir");
        let nox_dir = tmp.path.join(NOX_DIR_NAME);
        fs::create_dir_all(nox_dir.join("settings.json")).unwrap();

        let res = clean_local_app_data_with_retry(&tmp.path, 2, Duration::from_millis(10));
        assert!(res.is_err(), "non-file settings.json leftover must fail");
        assert!(nox_dir.join("settings.json").exists());
    }

    #[cfg(windows)]
    #[test]
    fn returns_error_on_locked_webview_file_and_succeeds_after_unlock() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = TempDir::new("locked");
        let wv_parent = tmp.path.join(WEBVIEW_PARENT_NAME);
        let wv_dir = wv_parent.join(WEBVIEW_DIR_NAME);
        fs::create_dir_all(&wv_dir).unwrap();

        let locked_path = wv_dir.join("locked.dat");
        let lock_handle = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .share_mode(0)
            .open(&locked_path)
            .expect("open locked file");

        let res = clean_local_app_data_with_retry(&tmp.path, 2, Duration::from_millis(10));
        assert!(res.is_err(), "locked EBWebView file must cause error");
        assert!(wv_dir.exists());

        drop(lock_handle);

        clean_local_app_data_with_retry(&tmp.path, 2, Duration::from_millis(10))
            .expect("cleanup after unlock should succeed");
        assert!(!wv_dir.exists());
        assert!(!wv_parent.exists());
    }

    #[cfg(windows)]
    #[test]
    fn refuses_junction_without_deleting_victim_files() {
        let tmp = TempDir::new("junction");
        let victim_nox = tmp.path.join("victim_nox");
        let victim_wv = tmp.path.join("victim_wv");
        let local_root = tmp.path.join("local");
        let wv_parent = local_root.join(WEBVIEW_PARENT_NAME);
        fs::create_dir_all(&victim_nox).unwrap();
        fs::create_dir_all(&victim_wv).unwrap();
        fs::create_dir_all(&wv_parent).unwrap();
        fs::write(victim_nox.join("settings.json"), b"important").unwrap();
        fs::write(victim_wv.join("keep.bin"), b"important").unwrap();

        let nox_junction = local_root.join(NOX_DIR_NAME);
        let wv_junction = wv_parent.join(WEBVIEW_DIR_NAME);
        for (link, target) in [(&nox_junction, &victim_nox), (&wv_junction, &victim_wv)] {
            let status = process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .status()
                .expect("invoke mklink /J");
            assert!(status.success(), "mklink /J should succeed on NTFS");
        }

        let res = clean_local_app_data_with_retry(&local_root, 2, Duration::from_millis(10));
        assert!(res.is_err(), "junction roots must be rejected");
        assert!(
            victim_nox.join("settings.json").exists(),
            "victim file behind Nox junction must not be deleted"
        );
        assert!(
            victim_wv.join("keep.bin").exists(),
            "victim file behind EBWebView junction must not be deleted"
        );
    }
}
