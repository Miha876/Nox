use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/icon_gen.rs"]
mod icon_gen;

fn build_uac_manifest(pkg_version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="{pkg_version}.0"
    processorArchitecture="amd64"
    name="io.github.miha876.nox"
    type="win32"
  />
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    )
}

fn ensure_file_bytes(path: &Path, bytes: &[u8]) {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("failed to create icons directory");
    }
    fs::write(path, bytes).expect("failed to write generated icon");
}

fn generate_app_icons(manifest_dir: &Path) {
    let icons_dir = manifest_dir.join("icons");
    let png_32 = icon_gen::encode_png(
        32,
        32,
        &icon_gen::render_rgba(32, icon_gen::IconStyle::Active),
    );
    let png_128 = icon_gen::encode_png(
        128,
        128,
        &icon_gen::render_rgba(128, icon_gen::IconStyle::Active),
    );
    let ico = icon_gen::encode_ico(icon_gen::IconStyle::Active);

    ensure_file_bytes(&icons_dir.join("32x32.png"), &png_32);
    ensure_file_bytes(&icons_dir.join("128x128.png"), &png_128);
    ensure_file_bytes(&icons_dir.join("icon.ico"), &ico);
}

fn is_valid_embedded_manifest_json(raw: &str) -> Result<(), String> {
    let parsed: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| "root value must be a JSON object".to_string())?;
    let commit = obj
        .get("bundle_commit")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if commit.len() < 7 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bundle_commit must be a valid hex commit hash".to_string());
    }
    let files = obj
        .get("files")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "files must be a non-empty JSON array".to_string())?;
    if files.is_empty() {
        return Err("files array must not be empty".to_string());
    }
    for (idx, item) in files.iter().enumerate() {
        let entry = item
            .as_object()
            .ok_or_else(|| format!("files[{idx}] must be an object"))?;
        let rel = entry.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let sha = entry.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
        let size = entry.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        if rel.is_empty() || rel.contains("..") {
            return Err(format!("files[{idx}].path is invalid"));
        }
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("files[{idx}].sha256 must be 64 hex chars"));
        }
        if size == 0 {
            return Err(format!("files[{idx}].size must be > 0"));
        }
    }
    Ok(())
}

fn prepare_embedded_manifest(manifest_dir: &Path) {
    let src_manifest = manifest_dir.join("embedded_manifest.json");
    println!("cargo:rerun-if-changed={}", src_manifest.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let dst = out_dir.join("embedded_manifest.json");
    let is_release = env::var("PROFILE").as_deref() == Ok("release");

    if src_manifest.is_file() {
        let content =
            fs::read_to_string(&src_manifest).expect("failed to read embedded_manifest.json");
        if let Err(reason) = is_valid_embedded_manifest_json(&content) {
            if is_release {
                panic!("Release build requires a valid src-tauri/embedded_manifest.json: {reason}");
            }
        }
        fs::write(&dst, content).expect("failed to copy embedded_manifest.json into OUT_DIR");
    } else if is_release {
        panic!("Release build requires src-tauri/embedded_manifest.json. Run scripts/fetch-bundle.ps1 first.");
    } else {
        fs::write(&dst, "null").expect("failed to write placeholder embedded_manifest.json");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon_gen.rs");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-env-changed=NOX_EMBED_UAC_MANIFEST");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR missing"));
    generate_app_icons(&manifest_dir);
    prepare_embedded_manifest(&manifest_dir);

    let embed_uac = env::var("PROFILE").as_deref() == Ok("release")
        || env::var("NOX_EMBED_UAC_MANIFEST").as_deref() == Ok("1");

    let mut attrs = tauri_build::Attributes::new();
    if embed_uac {
        let pkg_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION missing");
        let uac_manifest = build_uac_manifest(&pkg_version);
        let windows = tauri_build::WindowsAttributes::new().app_manifest(uac_manifest);
        attrs = attrs.windows_attributes(windows);
    }

    tauri_build::try_build(attrs).expect("failed to run tauri-build");
}
