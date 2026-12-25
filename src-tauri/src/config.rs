use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::models::Settings;

/// Имя файла-маркера установки, создаваемого установщиком Inno Setup рядом с `Nox.exe`.
pub const INSTALL_ID_FILENAME: &str = "nox-install.id";

/// Имя файла исключений локальных, приватных и FakeIP-подсетей для совместимости с VPN.
pub const VPN_EXCLUDE_IPSET_FILENAME: &str = "ipset-exclude.txt";

const VPN_EXCLUDE_SUBNETS: &str = "\
0.0.0.0/8\n\
10.0.0.0/8\n\
100.64.0.0/10\n\
127.0.0.0/8\n\
169.254.0.0/16\n\
172.16.0.0/12\n\
192.168.0.0/16\n\
198.18.0.0/15\n\
224.0.0.0/4\n\
240.0.0.0/4\n\
::1/128\n\
::/128\n\
fc00::/7\n\
fe80::/10\n";

const MAX_INSTALL_ID_FILE_BYTES: u64 = 1024;
const MAX_INSTALL_ID_LEN: usize = 256;

static SETTINGS_SAVE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_SETTINGS_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Результат чтения `settings.json` с признаком наличия сохранённой пользовательской конфигурации.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub warning: Option<String>,
    pub existed_on_disk: bool,
}

/// Возвращает каталог локальных данных Nox (`%LOCALAPPDATA%\Nox`).
pub fn app_data_dir() -> PathBuf {
    if let Some(local) = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return PathBuf::from(local).join("Nox");
    }
    if let Some(home) = std::env::var("USERPROFILE")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return PathBuf::from(home)
            .join("AppData")
            .join("Local")
            .join("Nox");
    }
    std::env::temp_dir().join("Nox")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn load_settings_state() -> LoadedSettings {
    load_settings_state_from(&settings_path())
}

fn backup_corrupt_settings_file(path: &Path) -> Option<PathBuf> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("settings.json");

    for attempt in 0..16u32 {
        let backup_name = if attempt == 0 {
            format!("{file_name}.bak-{ts}")
        } else {
            format!("{file_name}.bak-{ts}-{attempt}")
        };
        let backup_path = path.with_file_name(backup_name);
        if fs::symlink_metadata(&backup_path).is_ok() {
            continue;
        }
        if fs::copy(path, &backup_path).is_ok() {
            return Some(backup_path);
        }
        return None;
    }
    None
}

pub fn load_settings_state_from(path: &Path) -> LoadedSettings {
    // Строго различаем отсутствие файла и ошибку чтения/повреждённый JSON:
    // при наличии файла НЕ переводим приложение в режим «чистой установки» и сохраняем резервную копию.
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return LoadedSettings {
                settings: Settings::default(),
                warning: None,
                existed_on_disk: false,
            };
        }
        Err(e) => {
            return LoadedSettings {
                settings: Settings::default(),
                warning: Some(format!(
                    "Ошибка доступа к settings.json ({e}); исходный файл не изменён, применены параметры по умолчанию"
                )),
                existed_on_disk: true,
            };
        }
    };

    if !meta.is_file() {
        return LoadedSettings {
            settings: Settings::default(),
            warning: Some(
                "settings.json не является обычным файлом; исходный объект не изменён, применены параметры по умолчанию"
                    .to_string(),
            ),
            existed_on_disk: true,
        };
    }

    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(cfg) => LoadedSettings {
                settings: cfg,
                warning: None,
                existed_on_disk: true,
            },
            Err(e) => {
                let backup_note = match backup_corrupt_settings_file(path) {
                    Some(bak) => format!("; резервная копия сохранена: {}", bak.display()),
                    None => "; исходный файл оставлен без изменений".to_string(),
                };
                LoadedSettings {
                    settings: Settings::default(),
                    warning: Some(format!(
                        "Не удалось прочитать settings.json ({e}){backup_note}; применены параметры по умолчанию без повторного автоподбора"
                    )),
                    existed_on_disk: true,
                }
            }
        },
        Err(e) => LoadedSettings {
            settings: Settings::default(),
            warning: Some(format!(
                "Ошибка чтения settings.json ({e}); исходный файл не изменён, применены параметры по умолчанию"
            )),
            existed_on_disk: true,
        },
    }
}

/// Атомарно создаёт или обновляет файл `ipset-exclude.txt` в указанном каталоге данных.
pub fn ensure_vpn_exclude_ipset_in(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(VPN_EXCLUDE_IPSET_FILENAME);
    if let Ok(existing) = fs::read_to_string(&path) {
        if existing == VPN_EXCLUDE_SUBNETS {
            return Ok(path);
        }
    }

    fs::create_dir_all(dir)
        .map_err(|e| format!("Не удалось создать каталог исключений VPN: {e}"))?;

    let (tmp_path, mut tmp_file) = create_unique_temp_file(&path)?;
    let write_res = match tmp_file.write_all(VPN_EXCLUDE_SUBNETS.as_bytes()) {
        Ok(()) => tmp_file.sync_all(),
        Err(e) => Err(e),
    };
    drop(tmp_file);

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Не удалось записать ipset-exclude.txt: {e}"));
    }

    if let Err(e) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Не удалось обновить ipset-exclude.txt: {e}"));
    }

    Ok(path)
}

/// Возвращает путь к `%LOCALAPPDATA%\Nox\ipset-exclude.txt`, создавая файл при необходимости.
pub fn ensure_vpn_exclude_ipset() -> Result<PathBuf, String> {
    ensure_vpn_exclude_ipset_in(&app_data_dir())
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    save_settings_to(&settings_path(), settings)
}

fn create_unique_temp_file(path: &Path) -> Result<(PathBuf, File), String> {
    const MAX_ATTEMPTS: usize = 64;
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("settings.json");

    for _ in 0..MAX_ATTEMPTS {
        let seq = TEMP_SETTINGS_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_path = path.with_file_name(format!("{file_name}.{pid}.{nanos}.{seq}.tmp"));

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((tmp_path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!("Не удалось создать временный файл настроек: {e}"));
            }
        }
    }

    Err("Не удалось подобрать уникальное имя временного файла настроек".to_string())
}

pub fn save_settings_to(path: &Path, settings: &Settings) -> Result<(), String> {
    let _guard = SETTINGS_SAVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать каталог настроек: {e}"))?;
    }

    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Ошибка сериализации настроек: {e}"))?;

    let (tmp_path, mut tmp_file) = create_unique_temp_file(path)?;
    let write_res = match tmp_file.write_all(json.as_bytes()) {
        Ok(()) => tmp_file.sync_all(),
        Err(e) => Err(e),
    };
    drop(tmp_file);

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Не удалось записать временный файл настроек: {e}"));
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Не удалось сохранить settings.json: {e}"));
    }
    Ok(())
}

/// Извлекает и валидирует уникальный ASCII-идентификатор установки из содержимого `nox-install.id`.
/// Убирает BOM (UTF-8 / UTF-16LE / UTF-16BE) и пробельные символы по краям; пустые или не-ASCII
/// значения безопасно игнорируются (`None`).
pub fn parse_install_id_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_INSTALL_ID_FILE_BYTES {
        return None;
    }

    let decoded = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        std::str::from_utf8(rest).ok()?.to_owned()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        std::str::from_utf8(bytes).ok()?.to_owned()
    };

    let trimmed = decoded.trim_matches(|c: char| c == '\u{FEFF}' || c.is_whitespace());
    if trimmed.is_empty() || trimmed.len() > MAX_INSTALL_ID_LEN {
        return None;
    }

    if !trimmed.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        return None;
    }

    Some(trimmed.to_string())
}

/// Читает `nox-install.id` из указанного каталога приложения; при отсутствии файла возвращает `None`.
pub fn read_install_id_from_dir(app_dir: &Path) -> Option<String> {
    let path = app_dir.join(INSTALL_ID_FILENAME);
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_INSTALL_ID_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    parse_install_id_bytes(&bytes)
}

/// Читает `{app}\nox-install.id` рядом с `Nox.exe`. Отсутствие файла игнорируется (`None`).
pub fn read_install_id_near_exe() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    read_install_id_from_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DriverMode, StrategyId};
    use std::thread;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("nox_cfg_{name}_{nanos}"))
    }

    fn temp_settings_file(name: &str) -> PathBuf {
        temp_dir(name).join("settings.json")
    }

    #[test]
    fn roundtrip_save_and_load() {
        let path = temp_settings_file("roundtrip");
        let cfg = Settings {
            schema_version: crate::models::SETTINGS_SCHEMA_VERSION,
            strategy_id: StrategyId::Alt4,
            driver_mode: DriverMode::Extended,
            auto_connect: true,
            minimize_to_tray: false,
            start_minimized: true,
            game_filter: true,
            use_youtube_hostlist: false,
            auto_pause_on_vpn: true,
            theme: crate::models::ThemeMode::Light,
            accent_color: "#3b82f6".to_string(),
            onboarding_completed_version: Some("0.2.1".to_string()),
            intro_shown_install_id: Some("20261224-9f8e7d6c".to_string()),
            initial_benchmark_completed: true,
        };

        save_settings_to(&path, &cfg).expect("save");
        let loaded = load_settings_state_from(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings, cfg);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn missing_settings_file_returns_defaults_with_existed_false() {
        let path = temp_settings_file("missing");
        let loaded = load_settings_state_from(&path);
        assert!(loaded.warning.is_none());
        assert!(!loaded.existed_on_disk);
        assert_eq!(loaded.settings, Settings::default());
    }

    #[test]
    fn loads_v010_settings_without_onboarding_or_intro_fields() {
        let path = temp_settings_file("compat_v010");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir");
        }
        fs::write(
            &path,
            r#"{
                "strategy_id": "alt3",
                "driver_mode": "balanced",
                "auto_connect": true,
                "minimize_to_tray": true,
                "start_minimized": false,
                "game_filter": true,
                "use_youtube_hostlist": true
            }"#,
        )
        .expect("write");

        let loaded = load_settings_state_from(&path);
        assert!(
            loaded.warning.is_none(),
            "unexpected warning: {:?}",
            loaded.warning
        );
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings.strategy_id, StrategyId::Alt3);
        assert!(loaded.settings.auto_connect);
        assert_eq!(loaded.settings.onboarding_completed_version, None);
        assert_eq!(loaded.settings.intro_shown_install_id, None);
        assert!(!loaded.settings.initial_benchmark_completed);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn loads_v020_settings_preserving_choice_and_onboarding_version() {
        let path = temp_settings_file("compat_v020");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir");
        }
        fs::write(
            &path,
            r#"{
                "strategy_id": "alt5",
                "driver_mode": "tcp",
                "auto_connect": false,
                "minimize_to_tray": true,
                "start_minimized": false,
                "game_filter": false,
                "use_youtube_hostlist": true,
                "onboarding_completed_version": "0.2.0"
            }"#,
        )
        .expect("write");

        let loaded = load_settings_state_from(&path);
        assert!(
            loaded.warning.is_none(),
            "unexpected warning: {:?}",
            loaded.warning
        );
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings.strategy_id, StrategyId::Alt5);
        assert_eq!(loaded.settings.driver_mode, DriverMode::Tcp);
        assert_eq!(
            loaded.settings.onboarding_completed_version.as_deref(),
            Some("0.2.0")
        );
        assert_eq!(loaded.settings.intro_shown_install_id, None);
        assert!(!loaded.settings.initial_benchmark_completed);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn loads_v021_working_settings_on_upgrade_without_overwriting() {
        let path = temp_settings_file("compat_v021_upgrade");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir");
        }
        fs::write(
            &path,
            r#"{
                "strategy_id": "alt4",
                "driver_mode": "extended",
                "auto_connect": true,
                "minimize_to_tray": true,
                "start_minimized": false,
                "game_filter": true,
                "use_youtube_hostlist": false,
                "onboarding_completed_version": "0.2.1",
                "intro_shown_install_id": "20261224-v021-inst",
                "initial_benchmark_completed": true
            }"#,
        )
        .expect("write");

        let loaded = load_settings_state_from(&path);
        assert!(
            loaded.warning.is_none(),
            "unexpected warning: {:?}",
            loaded.warning
        );
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings.strategy_id, StrategyId::Alt4);
        assert_eq!(loaded.settings.driver_mode, DriverMode::Extended);
        assert!(loaded.settings.game_filter);
        assert!(!loaded.settings.use_youtube_hostlist);
        assert_eq!(
            loaded.settings.onboarding_completed_version.as_deref(),
            Some("0.2.1")
        );
        assert_eq!(
            loaded.settings.intro_shown_install_id.as_deref(),
            Some("20261224-v021-inst")
        );
        assert!(loaded.settings.initial_benchmark_completed);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn loads_v022_settings_with_legacy_flowseal_field_without_warning_or_reset() {
        let path = temp_settings_file("compat_v022_upgrade");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir");
        }
        fs::write(
            &path,
            r#"{
                "strategy_id": "alt4",
                "driver_mode": "extended",
                "auto_connect": true,
                "minimize_to_tray": true,
                "start_minimized": false,
                "game_filter": true,
                "use_youtube_hostlist": false,
                "discord_voice_flowseal": true,
                "onboarding_completed_version": "0.2.2",
                "intro_shown_install_id": "20261225-v022-inst",
                "initial_benchmark_completed": true
            }"#,
        )
        .expect("write");

        let loaded = load_settings_state_from(&path);
        assert!(
            loaded.warning.is_none(),
            "unexpected warning: {:?}",
            loaded.warning
        );
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings.strategy_id, StrategyId::Alt4);
        assert_eq!(loaded.settings.driver_mode, DriverMode::Extended);
        assert!(loaded.settings.auto_connect);
        assert!(loaded.settings.game_filter);
        assert!(!loaded.settings.use_youtube_hostlist);
        assert_eq!(
            loaded.settings.onboarding_completed_version.as_deref(),
            Some("0.2.2")
        );
        assert_eq!(
            loaded.settings.intro_shown_install_id.as_deref(),
            Some("20261225-v022-inst")
        );
        assert!(loaded.settings.initial_benchmark_completed);

        save_settings_to(&path, &loaded.settings).expect("resave");
        let saved_raw = fs::read_to_string(&path).expect("read saved");
        assert!(
            !saved_raw.contains("discord_voice_flowseal"),
            "removed field must not remain after resave"
        );

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn rejects_unknown_fields_and_falls_back_safely() {
        let path = temp_settings_file("unknown");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir");
        }
        fs::write(&path, r#"{"strategy_id":"preset2","custom_args":"--evil"}"#).expect("write");

        let loaded = load_settings_state_from(&path);
        assert!(loaded.warning.is_some());
        assert!(loaded.existed_on_disk);
        assert_eq!(loaded.settings, Settings::default());

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn parses_install_id_with_bom_whitespace_and_rejects_invalid() {
        assert_eq!(
            parse_install_id_bytes(b"20261224-ab12cd34\r\n"),
            Some("20261224-ab12cd34".to_string())
        );

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(b"  install_0.2.1_uuid-99 \t\r\n");
        assert_eq!(
            parse_install_id_bytes(&utf8_bom),
            Some("install_0.2.1_uuid-99".to_string())
        );

        let mut utf16le = vec![0xFF, 0xFE];
        for u in "  nox-id-42 \r\n".encode_utf16() {
            utf16le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            parse_install_id_bytes(&utf16le),
            Some("nox-id-42".to_string())
        );

        assert_eq!(parse_install_id_bytes(b""), None);
        assert_eq!(parse_install_id_bytes(b"\xEF\xBB\xBF   \r\n\t "), None);
        assert_eq!(parse_install_id_bytes("кириллица".as_bytes()), None);
        assert_eq!(parse_install_id_bytes(b"line1\nline2"), None);
        assert_eq!(parse_install_id_bytes(&vec![b'a'; 1025]), None);
    }

    #[test]
    fn reads_install_id_from_dir_and_ignores_missing_file() {
        let dir = temp_dir("install_id");
        fs::create_dir_all(&dir).expect("mkdir");

        assert_eq!(read_install_id_from_dir(&dir), None);

        let id_path = dir.join(INSTALL_ID_FILENAME);
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice(b"  nox-021-reinstall-777  \r\n");
        fs::write(&id_path, raw).expect("write install id");

        assert_eq!(
            read_install_id_from_dir(&dir),
            Some("nox-021-reinstall-777".to_string())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_save_settings_does_not_corrupt_or_collide() {
        let path = temp_settings_file("concurrent");
        let mut handles = Vec::new();
        for idx in 0..8usize {
            let p = path.clone();
            handles.push(thread::spawn(move || {
                let cfg = Settings {
                    intro_shown_install_id: Some(format!("install-{idx}")),
                    initial_benchmark_completed: true,
                    ..Settings::default()
                };
                save_settings_to(&p, &cfg).expect("concurrent save must succeed");
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
        let loaded = load_settings_state_from(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.existed_on_disk);
        assert!(loaded.settings.initial_benchmark_completed);
        assert!(loaded.settings.intro_shown_install_id.is_some());

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn repeated_save_overwrites_existing_settings_without_leaving_temp_files() {
        let path = temp_settings_file("overwrite");

        let first = Settings {
            schema_version: crate::models::SETTINGS_SCHEMA_VERSION,
            strategy_id: StrategyId::Alt3,
            driver_mode: DriverMode::Tcp,
            auto_connect: false,
            minimize_to_tray: true,
            start_minimized: false,
            game_filter: false,
            use_youtube_hostlist: true,
            auto_pause_on_vpn: true,
            theme: crate::models::ThemeMode::Dark,
            accent_color: crate::models::DEFAULT_ACCENT_COLOR.to_string(),
            onboarding_completed_version: Some("0.2.0".to_string()),
            intro_shown_install_id: Some("install-first".to_string()),
            initial_benchmark_completed: false,
        };
        save_settings_to(&path, &first).expect("first save");
        let loaded_first = load_settings_state_from(&path);
        assert!(loaded_first.warning.is_none());
        assert!(loaded_first.existed_on_disk);
        assert_eq!(loaded_first.settings, first);

        let second = Settings {
            schema_version: crate::models::SETTINGS_SCHEMA_VERSION,
            strategy_id: StrategyId::Alt5,
            driver_mode: DriverMode::Extended,
            auto_connect: true,
            minimize_to_tray: false,
            start_minimized: true,
            game_filter: true,
            use_youtube_hostlist: false,
            auto_pause_on_vpn: false,
            theme: crate::models::ThemeMode::Light,
            accent_color: "#f59e0b".to_string(),
            onboarding_completed_version: Some("0.2.1".to_string()),
            intro_shown_install_id: Some("install-second".to_string()),
            initial_benchmark_completed: true,
        };
        save_settings_to(&path, &second).expect("second save must replace existing file");
        let loaded_second = load_settings_state_from(&path);
        assert!(loaded_second.warning.is_none());
        assert!(loaded_second.existed_on_disk);
        assert_eq!(loaded_second.settings, second);

        if let Some(dir) = path.parent() {
            let leftover_tmps: Vec<_> = fs::read_dir(dir)
                .expect("read_dir")
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("tmp"))
                .collect();
            assert!(
                leftover_tmps.is_empty(),
                "leftover temp files found: {:?}",
                leftover_tmps
            );
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn ensures_vpn_exclude_ipset_with_private_and_fakeip_ranges() {
        let dir = temp_dir("ipset_exclude");
        let path = ensure_vpn_exclude_ipset_in(&dir).expect("create ipset-exclude");
        assert!(path.is_file());
        let text = fs::read_to_string(&path).expect("read ipset-exclude");
        assert!(text.contains("127.0.0.0/8"));
        assert!(text.contains("10.0.0.0/8"));
        assert!(text.contains("192.168.0.0/16"));
        assert!(text.contains("198.18.0.0/15"));
        assert!(text.contains("fc00::/7"));
        assert!(text.contains("fe80::/10"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_vpn_exclude_ipset_fails_when_target_dir_is_a_file() {
        let dir = temp_dir("ipset_file_collision");
        fs::create_dir_all(&dir).expect("mkdir");
        let file_instead_of_dir = dir.join("not-a-dir");
        fs::write(&file_instead_of_dir, b"x").expect("write file");
        assert!(ensure_vpn_exclude_ipset_in(&file_instead_of_dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_unknown_field_settings_preserve_original_and_create_backup() {
        for (name, payload) in [
            ("corrupt_json", "{invalid json"),
            (
                "unknown_field",
                r#"{"strategy_id":"alt4","future_flag":123}"#,
            ),
        ] {
            let path = temp_settings_file(name);
            let parent = path.parent().expect("parent");
            fs::create_dir_all(parent).expect("mkdir parent");
            fs::write(&path, payload).expect("write bad settings");
            let loaded = load_settings_state_from(&path);
            assert!(
                loaded.existed_on_disk,
                "{name} must keep existed_on_disk=true"
            );
            assert!(loaded.warning.is_some(), "{name} must emit warning");
            assert_eq!(fs::read_to_string(&path).expect("read back"), payload);

            let has_backup = fs::read_dir(parent)
                .expect("read_dir")
                .filter_map(|e| e.ok())
                .any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("settings.json.bak-")
                });
            assert!(has_backup, "{name} must create backup copy");
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn legacy_v023_and_v026_settings_migrate_to_schema_v2() {
        let path = temp_settings_file("migrate_v026");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("mkdir parent");
        }
        let legacy = r##"{
            "strategy_id": "alt4",
            "driver_mode": "extended",
            "auto_connect": true,
            "minimize_to_tray": true,
            "start_minimized": false,
            "game_filter": true,
            "use_youtube_hostlist": false,
            "auto_pause_on_vpn": true,
            "theme": "light",
            "accent_color": "#10b981",
            "onboarding_completed_version": "0.2.6",
            "intro_shown_install_id": "inst-026",
            "initial_benchmark_completed": true
        }"##;
        fs::write(&path, legacy).expect("write legacy");
        let loaded = load_settings_state_from(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.existed_on_disk);
        assert_eq!(
            loaded.settings.schema_version,
            crate::models::SETTINGS_SCHEMA_VERSION
        );
        assert_eq!(loaded.settings.strategy_id, StrategyId::Alt4);
        assert_eq!(loaded.settings.accent_color, "#10b981");
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
