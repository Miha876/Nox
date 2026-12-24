use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::strategies::clean_win_path;

/// Имя задачи в Планировщике заданий Windows (очищается при удалении Nox).
pub const TASK_NAME: &str = "NoxAutostart";

static TEMP_XML_COUNTER: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
                    let write_res = file
                        .write_all(xml.as_bytes())
                        .and_then(|()| file.sync_all());
                    drop(file);
                    write_res.map_err(|e| {
                        format!("Не удалось записать XML задачи автозагрузки: {e}")
                    })?;
                    return Ok(guard);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(format!(
                        "Не удалось создать временный XML в защищённом каталоге {}: {e}",
                        protected_dir.display()
                    ));
                }
            }
        }

        Err("Не удалось сгенерировать уникальное имя временного XML для задачи автозагрузки".to_string())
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

/// Строит XML-определение задачи Планировщика заданий Windows для свёрнутого автозапуска.
pub fn build_task_xml(exe_path: &Path, work_dir: &Path) -> String {
    let cmd = xml_escape(&clean_win_path(exe_path));
    let dir = xml_escape(&clean_win_path(work_dir));

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Nox</Author>
    <Description>Автозагрузка клиента Nox (zapret2) свёрнутым в системный трей при входе в Windows</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{cmd}</Command>
      <Arguments>--minimized</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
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

/// Проверяет наличие задачи `NoxAutostart` в Планировщике заданий Windows.
pub fn is_autostart_enabled() -> bool {
    if !cfg!(windows) {
        return false;
    }
    match run_schtasks(&["/Query", "/TN", TASK_NAME]) {
        Ok(out) => out.status.success(),
        Err(_) => false,
    }
}

/// Включает или отключает автозагрузку через Планировщик заданий Windows.
/// Включение возможно только при явном согласии пользователя (`consent_confirmed == true`).
pub fn set_autostart(enabled: bool, consent_confirmed: bool) -> Result<bool, String> {
    if enabled && !consent_confirmed {
        return Err(
            "Для включения автозагрузки требуется явное подтверждение пользователя".to_string(),
        );
    }

    if !cfg!(windows) {
        return Err("Планировщик заданий доступен только в Windows".to_string());
    }

    if !enabled {
        let out = run_schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
        if out.status.success() || !is_autostart_enabled() {
            return Ok(false);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("Не удалось удалить задачу {TASK_NAME}: {stderr}"));
    }

    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь к Nox.exe: {e}"))?;
    let canon_exe = fs::canonicalize(&exe_path).unwrap_or(exe_path);
    let work_dir = canon_exe
        .parent()
        .ok_or_else(|| "Не удалось определить рабочий каталог Nox.exe".to_string())?;

    let xml = build_task_xml(&canon_exe, work_dir);

    // Временный XML создаётся исключительно в защищённом каталоге установки (Program Files\Nox)
    // с уникальным именем и флагом create_new(true), а затем гарантированно удаляется через Drop.
    let temp_xml = TempXmlGuard::create_in(work_dir, &xml)?;
    let xml_arg = clean_win_path(temp_xml.path());
    let out = run_schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &xml_arg, "/F"])?;
    drop(temp_xml);

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!(
            "Не удалось создать задачу автозагрузки {TASK_NAME} (требуются права администратора): {detail}"
        ));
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
    }

    #[test]
    fn task_xml_contains_minimized_highest_and_escapes_paths() {
        let exe = Path::new(r"C:\Program Files\Nox & Test\Nox.exe");
        let dir = Path::new(r"C:\Program Files\Nox & Test");
        let xml = build_task_xml(exe, dir);

        assert!(xml.contains("<Arguments>--minimized</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("Nox &amp; Test"));
        assert!(!xml.contains("Nox & Test"));
    }

    #[test]
    fn temp_xml_guard_uses_unique_name_and_cleans_up_on_drop() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("nox_autostart_guard_{nanos}"));
        fs::create_dir_all(&dir).expect("mkdir");

        let saved_path;
        {
            let guard_a = TempXmlGuard::create_in(&dir, "<Task/>").expect("create a");
            let guard_b = TempXmlGuard::create_in(&dir, "<Task/>").expect("create b");
            assert_ne!(guard_a.path(), guard_b.path());
            assert!(guard_a.path().is_file());
            assert_eq!(fs::read_to_string(guard_a.path()).expect("read"), "<Task/>");
            saved_path = guard_a.path().to_path_buf();
        }

        assert!(!saved_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
