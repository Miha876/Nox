use std::fs;
use std::path::{Path, PathBuf};

use crate::models::Settings;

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
        return PathBuf::from(home).join("AppData").join("Local").join("Nox");
    }
    std::env::temp_dir().join("Nox")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn load_settings() -> (Settings, Option<String>) {
    load_settings_from(&settings_path())
}

pub fn load_settings_from(path: &Path) -> (Settings, Option<String>) {
    if !path.is_file() {
        return (Settings::default(), None);
    }
    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                Settings::default(),
                Some(format!(
                    "Не удалось прочитать settings.json ({e}); применены параметры по умолчанию"
                )),
            ),
        },
        Err(e) => (
            Settings::default(),
            Some(format!("Ошибка чтения settings.json: {e}")),
        ),
    }
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    save_settings_to(&settings_path(), settings)
}

pub fn save_settings_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать каталог настроек: {e}"))?;
    }

    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Ошибка сериализации настроек: {e}"))?;

    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json.as_bytes())
        .map_err(|e| format!("Не удалось записать временный файл настроек: {e}"))?;

    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path)
        .map_err(|e| format!("Не удалось сохранить settings.json: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DriverMode, StrategyId};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_settings_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir()
            .join(format!("nox_cfg_{name}_{nanos}"))
            .join("settings.json")
    }

    #[test]
    fn roundtrip_save_and_load() {
        let path = temp_settings_file("roundtrip");
        let cfg = Settings {
            strategy_id: StrategyId::Alt4,
            driver_mode: DriverMode::Extended,
            auto_connect: true,
            minimize_to_tray: false,
            start_minimized: true,
            game_filter: true,
            use_youtube_hostlist: false,
            onboarding_completed_version: Some("0.2.0".to_string()),
        };

        save_settings_to(&path, &cfg).expect("save");
        let (loaded, warn) = load_settings_from(&path);
        assert!(warn.is_none());
        assert_eq!(loaded, cfg);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn loads_v010_settings_without_onboarding_field() {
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

        let (loaded, warn) = load_settings_from(&path);
        assert!(warn.is_none(), "unexpected warning: {warn:?}");
        assert_eq!(loaded.strategy_id, StrategyId::Alt3);
        assert!(loaded.auto_connect);
        assert_eq!(loaded.onboarding_completed_version, None);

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
        fs::write(
            &path,
            r#"{"strategy_id":"preset2","custom_args":"--evil"}"#,
        )
        .expect("write");

        let (loaded, warn) = load_settings_from(&path);
        assert!(warn.is_some());
        assert_eq!(loaded, Settings::default());

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
