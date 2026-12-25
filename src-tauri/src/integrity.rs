use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::models::IntegrityReport;
use crate::strategies::{clean_win_path, BUNDLE_COMMIT, REQUIRED_ENGINE_FILES};

const EMBEDDED_MANIFEST_RAW: &str =
    include_str!(concat!(env!("OUT_DIR"), "/embedded_manifest.json"));

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineManifest {
    bundle_commit: String,
    files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    path: String,
    sha256: String,
    size: u64,
}

/// Возвращает каталог `engine` строго рядом с текущим исполняемым файлом `Nox.exe`.
/// Пути из `%APPDATA%`, `%TEMP%`, `PATH` или UI никогда не используются.
pub fn resolve_engine_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к Nox.exe: {e}"))?;
    let parent = exe
        .parent()
        .ok_or_else(|| "Не удалось определить каталог установки Nox".to_string())?;
    Ok(parent.join("engine"))
}

fn is_symlink_or_reparse(path: &Path) -> Result<bool, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Нет доступа к метаданным {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(true);
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Ok(true);
        }
    }

    Ok(false)
}

fn validate_safe_relative_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains(':') {
        return Err(format!(
            "Недопустимый относительный путь в манифесте: {rel}"
        ));
    }
    let normalized = rel.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            _ => {
                return Err(format!(
                    "Обнаружен выход за пределы каталога в манифесте: {rel}"
                ));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err("Пустой путь в манифесте целостности".to_string());
    }
    Ok(out)
}

fn compute_sha256(path: &Path) -> Result<(String, u64), String> {
    let file =
        File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Ошибка чтения {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }

    Ok((hex, total))
}

fn load_manifest_from_sources(
    embedded_raw: &str,
    engine_dir: &Path,
    allow_disk_fallback: bool,
) -> Result<(EngineManifest, String), String> {
    let trimmed = embedded_raw.trim();
    if !trimmed.is_empty() && trimmed != "null" {
        let parsed: EngineManifest = serde_json::from_str(trimmed)
            .map_err(|e| format!("Повреждён встроенный SHA-256 манифест: {e}"))?;
        return Ok((parsed, "встроенный в Nox.exe".to_string()));
    }

    if !allow_disk_fallback {
        return Err(
            "В релизной сборке отсутствует встроенный SHA-256 манифест целостности. Переустановите официальную сборку Nox."
                .to_string(),
        );
    }

    let disk_manifest = engine_dir.join("manifest.sha256.json");
    if !disk_manifest.is_file() {
        return Err(
            "Не найден комплект winws2 (engine\\manifest.sha256.json). Установите Nox через официальный установщик или выполните scripts\\fetch-bundle.ps1."
                .to_string(),
        );
    }
    if is_symlink_or_reparse(&disk_manifest)? {
        return Err("Отказано: manifest.sha256.json является символической ссылкой".to_string());
    }

    let raw = fs::read_to_string(&disk_manifest)
        .map_err(|e| format!("Не удалось прочитать manifest.sha256.json: {e}"))?;
    let parsed: EngineManifest = serde_json::from_str(&raw)
        .map_err(|e| format!("Некорректный формат manifest.sha256.json: {e}"))?;
    Ok((parsed, "manifest.sha256.json".to_string()))
}

fn load_manifest(engine_dir: &Path) -> Result<(EngineManifest, String), String> {
    load_manifest_from_sources(EMBEDDED_MANIFEST_RAW, engine_dir, cfg!(debug_assertions))
}

/// Проверяет подлинность и целостность всех файлов комплекта `winws2` перед запуском.
pub fn verify_engine_integrity(engine_dir: &Path) -> IntegrityReport {
    let display_dir = clean_win_path(engine_dir);
    let mut errors = Vec::new();

    if !engine_dir.is_dir() {
        errors.push(format!("Каталог движка не найден: {display_dir}"));
        return IntegrityReport {
            ok: false,
            source: "отсутствует".to_string(),
            checked_files: 0,
            engine_dir: display_dir,
            bundle_commit: BUNDLE_COMMIT.to_string(),
            errors,
        };
    }

    match is_symlink_or_reparse(engine_dir) {
        Ok(true) => {
            errors.push(
                "Каталог engine не может быть символической ссылкой или junction".to_string(),
            );
            return IntegrityReport {
                ok: false,
                source: "заблокировано".to_string(),
                checked_files: 0,
                engine_dir: display_dir,
                bundle_commit: BUNDLE_COMMIT.to_string(),
                errors,
            };
        }
        Err(e) => {
            errors.push(e);
            return IntegrityReport {
                ok: false,
                source: "ошибка".to_string(),
                checked_files: 0,
                engine_dir: display_dir,
                bundle_commit: BUNDLE_COMMIT.to_string(),
                errors,
            };
        }
        Ok(false) => {}
    }

    let (manifest, source) = match load_manifest(engine_dir) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            return IntegrityReport {
                ok: false,
                source: "отсутствует".to_string(),
                checked_files: 0,
                engine_dir: display_dir,
                bundle_commit: BUNDLE_COMMIT.to_string(),
                errors,
            };
        }
    };

    verify_with_manifest(engine_dir, &manifest, &source)
}

fn verify_with_manifest(
    engine_dir: &Path,
    manifest: &EngineManifest,
    source: &str,
) -> IntegrityReport {
    let display_dir = clean_win_path(engine_dir);
    let mut errors = Vec::new();

    if manifest.bundle_commit != BUNDLE_COMMIT {
        errors.push(format!(
            "Несовпадение коммита zapret-win-bundle: ожидался {BUNDLE_COMMIT}, в манифесте {}",
            manifest.bundle_commit
        ));
    }

    let canon_root = match fs::canonicalize(engine_dir) {
        Ok(p) => p,
        Err(e) => {
            errors.push(format!("Не удалось канонизировать каталог engine: {e}"));
            return IntegrityReport {
                ok: false,
                source: source.to_string(),
                checked_files: 0,
                engine_dir: display_dir,
                bundle_commit: manifest.bundle_commit.clone(),
                errors,
            };
        }
    };

    let mut manifest_paths_lower = HashSet::new();
    let mut checked = 0usize;

    for entry in &manifest.files {
        let rel_normalized = entry.path.replace('\\', "/");
        manifest_paths_lower.insert(rel_normalized.to_ascii_lowercase());

        let rel_path = match validate_safe_relative_path(&rel_normalized) {
            Ok(p) => p,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };

        // Проверяем отсутствие символических ссылок/junction на каждом сегменте пути
        let mut cur = engine_dir.to_path_buf();
        let mut reparse_found = false;
        for comp in rel_path.components() {
            cur.push(comp);
            match is_symlink_or_reparse(&cur) {
                Ok(true) => {
                    errors.push(format!(
                        "Обнаружена символическая ссылка или junction: {}",
                        rel_normalized
                    ));
                    reparse_found = true;
                    break;
                }
                Err(_) => {
                    errors.push(format!("Отсутствует файл комплекта: {rel_normalized}"));
                    reparse_found = true;
                    break;
                }
                Ok(false) => {}
            }
        }
        if reparse_found {
            continue;
        }

        let canon_file = match fs::canonicalize(&cur) {
            Ok(p) => p,
            Err(e) => {
                errors.push(format!("Не удалось проверить путь {rel_normalized}: {e}"));
                continue;
            }
        };

        if !canon_file.starts_with(&canon_root) {
            errors.push(format!(
                "Файл {rel_normalized} выходит за пределы каталога engine"
            ));
            continue;
        }

        match compute_sha256(&canon_file) {
            Ok((hash, size)) => {
                let expected_hash = entry.sha256.to_ascii_lowercase();
                if size != entry.size || hash != expected_hash {
                    errors.push(format!(
                        "Нарушена целостность {rel_normalized} (SHA-256 или размер не совпадают)"
                    ));
                } else {
                    checked += 1;
                }
            }
            Err(e) => errors.push(e),
        }
    }

    // Убеждаемся, что все обязательные файлы присутствуют в манифесте
    for required in REQUIRED_ENGINE_FILES {
        if !manifest_paths_lower.contains(&required.to_ascii_lowercase()) {
            errors.push(format!(
                "В манифесте отсутствует обязательный файл: {required}"
            ));
        }
    }

    // Защита от DLL/SYS sideloading: в корне engine не должно быть посторонних исполняемых модулей
    if let Ok(entries) = fs::read_dir(engine_dir) {
        for item in entries.flatten() {
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let is_binary =
                lower.ends_with(".exe") || lower.ends_with(".dll") || lower.ends_with(".sys");
            if is_binary && !manifest_paths_lower.contains(&lower) {
                errors.push(format!(
                    "Обнаружен несанкционированный бинарный файл в engine: {name}"
                ));
            }
        }
    }

    IntegrityReport {
        ok: errors.is_empty() && checked >= REQUIRED_ENGINE_FILES.len(),
        source: source.to_string(),
        checked_files: checked,
        engine_dir: display_dir,
        bundle_commit: manifest.bundle_commit.clone(),
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nox_integrity_{label}_{nanos}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn populate_valid_engine(root: &Path) -> EngineManifest {
        let mut files = Vec::new();
        for rel in REQUIRED_ENGINE_FILES {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("mkdir");
            }
            let data = format!("fixture-content-for-{rel}");
            fs::write(&full, data.as_bytes()).expect("write fixture");
            let (hash, size) = compute_sha256(&full).expect("sha256");
            files.push(ManifestFile {
                path: (*rel).to_string(),
                sha256: hash,
                size,
            });
        }
        EngineManifest {
            bundle_commit: BUNDLE_COMMIT.to_string(),
            files,
        }
    }

    #[test]
    fn valid_engine_passes_verification() {
        let dir = make_temp_dir("ok");
        let manifest = populate_valid_engine(&dir);
        let report = verify_with_manifest(&dir, &manifest, "test");
        assert!(report.ok, "errors: {:?}", report.errors);
        assert_eq!(report.checked_files, REQUIRED_ENGINE_FILES.len());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_file_fails_verification() {
        let dir = make_temp_dir("tamper");
        let manifest = populate_valid_engine(&dir);
        fs::write(dir.join("winws2.exe"), b"tampered-binary").expect("tamper");
        let report = verify_with_manifest(&dir, &manifest, "test");
        assert!(!report.ok);
        assert!(report.errors.iter().any(|e| e.contains("winws2.exe")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rogue_dll_sideload_is_rejected() {
        let dir = make_temp_dir("sideload");
        let manifest = populate_valid_engine(&dir);
        fs::write(dir.join("evil.dll"), b"rogue").expect("write evil dll");
        let report = verify_with_manifest(&dir, &manifest, "test");
        assert!(!report.ok);
        assert!(report.errors.iter().any(|e| e.contains("evil.dll")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_traversal_in_manifest_is_rejected() {
        assert!(validate_safe_relative_path("../winws2.exe").is_err());
        assert!(validate_safe_relative_path(r"C:\Windows\cmd.exe").is_err());
        assert!(validate_safe_relative_path("/etc/passwd").is_err());
        assert!(validate_safe_relative_path("lua/zapret-lib.lua").is_ok());
    }

    #[test]
    fn release_mode_rejects_disk_fallback_when_embedded_missing() {
        let dir = make_temp_dir("release_no_fallback");
        let manifest_json = serde_json::json!({
            "bundle_commit": BUNDLE_COMMIT,
            "files": []
        })
        .to_string();
        fs::write(dir.join("manifest.sha256.json"), manifest_json).expect("write disk manifest");

        let res = load_manifest_from_sources("null", &dir, false);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("встроенный SHA-256 манифест"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_mode_allows_disk_fallback_when_embedded_missing() {
        let dir = make_temp_dir("debug_fallback");
        let manifest_json = serde_json::json!({
            "bundle_commit": BUNDLE_COMMIT,
            "files": []
        })
        .to_string();
        fs::write(dir.join("manifest.sha256.json"), manifest_json).expect("write disk manifest");

        let (parsed, source) =
            load_manifest_from_sources("null", &dir, true).expect("debug fallback should work");
        assert_eq!(parsed.bundle_commit, BUNDLE_COMMIT);
        assert_eq!(source, "manifest.sha256.json");
        let _ = fs::remove_dir_all(&dir);
    }
}
