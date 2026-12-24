use std::path::Path;

use crate::models::{DriverMode, Settings, StrategyId, StrategyInfo};

/// Закреплённый коммит официального репозитория `bol-van/zapret-win-bundle`.
pub const BUNDLE_COMMIT: &str = "12ca9245f2bac518ad412268e1387698f12e89d5";

/// Обязательный минимум файлов официального bundle для запуска `winws2.exe` на Windows 10/11 x64.
pub const REQUIRED_ENGINE_FILES: &[&str] = &[
    "winws2.exe",
    "WinDivert.dll",
    "WinDivert64.sys",
    "cygwin1.dll",
    "lua/zapret-lib.lua",
    "lua/zapret-antidpi.lua",
    "files/quic_initial_www_google_com.bin",
    "files/list-youtube.txt",
    "windivert.filter/windivert_part.discord_media.txt",
    "windivert.filter/windivert_part.stun.txt",
    "windivert.filter/windivert_part.wireguard.txt",
    "windivert.filter/windivert_part.quic_initial_ietf.txt",
];

/// Возвращает список всех поддерживаемых стратегий ALT на базе `preset2_example.cmd`.
pub fn all_strategies() -> Vec<StrategyInfo> {
    vec![
        StrategyInfo {
            id: StrategyId::Preset2,
            name: "ALT",
            tag: "Штатная preset2",
            desc: "preset2_example · fake + multidisorder + QUIC",
            summary: "Официальный профиль из preset2_example.cmd без изменений логики desync",
        },
        StrategyInfo {
            id: StrategyId::Alt2,
            name: "ALT 2",
            tag: "fakedsplit",
            desc: "fakedsplit + tcp_seq=-10000 · без multidisorder",
            summary: "Заменяет multidisorder на fakedsplit с autottl и tcp_md5 для TLS",
        },
        StrategyInfo {
            id: StrategyId::Alt3,
            name: "ALT 3",
            tag: "autottl",
            desc: "ip_autottl + multidisorder · без tcp_md5",
            summary: "Использует ip_autottl/ip6_autottl вместо tcp_md5 для сетей с фильтрацией TCP-опций",
        },
        StrategyInfo {
            id: StrategyId::Alt4,
            name: "ALT 4",
            tag: "tcp_seq",
            desc: "tcp_seq=-10000 + multidisorder · без tcp_md5",
            summary: "Сдвиг последовательности tcp_seq=-10000 без опции tcp_md5",
        },
        StrategyInfo {
            id: StrategyId::Alt5,
            name: "ALT 5",
            tag: "repeats=11",
            desc: "усиленный fake (repeats=11) + sni=www.google.com",
            summary: "Расширенный fake repeats=11 и multidisorder pos=1,midsld для всего TLS-трафика",
        },
        StrategyInfo {
            id: StrategyId::Alt6,
            name: "ALT 6",
            tag: "Щадящий",
            desc: "multidisorder для TLS · минимум fake-пакетов",
            summary: "Минимальная нагрузка: фрагментация TLS без избыточных fake-повторов",
        },
    ]
}

/// Убирает префикс расширенного пути Windows (`\\?\`), чтобы Cygwin-бинарник `winws2.exe`
/// корректно открывал файлы по абсолютному пути.
pub fn clean_win_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.into_owned()
    }
}

fn engine_file_arg(engine_dir: &Path, rel_parts: &[&str]) -> String {
    let mut full = engine_dir.to_path_buf();
    for part in rel_parts {
        full.push(part);
    }
    clean_win_path(&full)
}

/// Формирует строго типизированный список аргументов для `winws2.exe`.
///
/// Все параметры жёстко заданы в коде на основе `preset2_example.cmd` из официального
/// `bol-van/zapret-win-bundle`. Пользовательский ввод не может подставлять произвольные флаги.
pub fn build_winws2_args(engine_dir: &Path, settings: &Settings) -> Vec<String> {
    let include_quic = !matches!(settings.driver_mode, DriverMode::Tcp);
    let include_udp_voice =
        matches!(settings.driver_mode, DriverMode::Extended) || settings.game_filter;

    let lua_lib = engine_file_arg(engine_dir, &["lua", "zapret-lib.lua"]);
    let lua_antidpi = engine_file_arg(engine_dir, &["lua", "zapret-antidpi.lua"]);
    let blob_quic_google = engine_file_arg(engine_dir, &["files", "quic_initial_www_google_com.bin"]);
    let hostlist_youtube = engine_file_arg(engine_dir, &["files", "list-youtube.txt"]);

    let mut args = vec![
        "--wf-tcp-out=80,443".to_string(),
        format!("--lua-init=@{lua_lib}"),
        format!("--lua-init=@{lua_antidpi}"),
        "--lua-init=fake_default_tls = tls_mod(fake_default_tls,'rnd,rndsni')".to_string(),
    ];

    if include_quic {
        args.push(format!("--blob=quic_google:@{blob_quic_google}"));
    }

    if include_udp_voice {
        args.push(format!(
            "--wf-raw-part=@{}",
            engine_file_arg(
                engine_dir,
                &["windivert.filter", "windivert_part.discord_media.txt"]
            )
        ));
        args.push(format!(
            "--wf-raw-part=@{}",
            engine_file_arg(engine_dir, &["windivert.filter", "windivert_part.stun.txt"])
        ));
        args.push(format!(
            "--wf-raw-part=@{}",
            engine_file_arg(
                engine_dir,
                &["windivert.filter", "windivert_part.wireguard.txt"]
            )
        ));
    }

    if include_quic {
        args.push(format!(
            "--wf-raw-part=@{}",
            engine_file_arg(
                engine_dir,
                &["windivert.filter", "windivert_part.quic_initial_ietf.txt"]
            )
        ));
    }

    // 1. HTTP (TCP 80)
    args.push("--filter-tcp=80".to_string());
    args.push("--filter-l7=http".to_string());
    args.push("--out-range=-d10".to_string());
    args.push("--payload=http_req".to_string());
    match settings.strategy_id {
        StrategyId::Alt3 | StrategyId::Alt4 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_http:ip_autottl=-2,3-20:ip6_autottl=-2,3-20"
                    .to_string(),
            );
            args.push(
                "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20".to_string(),
            );
        }
        StrategyId::Alt6 => {
            args.push(
                "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                    .to_string(),
            );
        }
        StrategyId::Preset2 | StrategyId::Alt2 | StrategyId::Alt5 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_http:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                    .to_string(),
            );
            args.push(
                "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                    .to_string(),
            );
        }
    }

    // 2. TLS YouTube hostlist (TCP 443) — штатный выделенный профиль из preset2_example.cmd
    if settings.use_youtube_hostlist {
        args.push("--new".to_string());
        args.push("--filter-tcp=443".to_string());
        args.push("--filter-l7=tls".to_string());
        args.push(format!("--hostlist={hostlist_youtube}"));
        args.push("--out-range=-d10".to_string());
        args.push("--payload=tls_client_hello".to_string());
        push_tls_youtube_desync(&mut args, settings.strategy_id);
    }

    // 3. Общий TLS (TCP 443)
    args.push("--new".to_string());
    args.push("--filter-tcp=443".to_string());
    args.push("--filter-l7=tls".to_string());
    args.push("--out-range=-d10".to_string());
    args.push("--payload=tls_client_hello".to_string());
    push_tls_general_desync(&mut args, settings.strategy_id);

    // 4. QUIC (UDP 443)
    if include_quic {
        let quic_repeats = if matches!(settings.strategy_id, StrategyId::Alt6) {
            2
        } else {
            11
        };

        if settings.use_youtube_hostlist {
            args.push("--new".to_string());
            args.push("--filter-udp=443".to_string());
            args.push("--filter-l7=quic".to_string());
            args.push(format!("--hostlist={hostlist_youtube}"));
            args.push("--payload=quic_initial".to_string());
            args.push(format!("--lua-desync=fake:blob=quic_google:repeats={quic_repeats}"));
        }

        args.push("--new".to_string());
        args.push("--filter-udp=443".to_string());
        args.push("--filter-l7=quic".to_string());
        args.push("--payload=quic_initial".to_string());
        args.push(format!(
            "--lua-desync=fake:blob=fake_default_quic:repeats={quic_repeats}"
        ));
    }

    // 5. WireGuard / STUN / Discord (UDP raw filter)
    if include_udp_voice {
        args.push("--new".to_string());
        args.push("--filter-l7=wireguard,stun,discord".to_string());
        args.push(
            "--payload=wireguard_initiation,wireguard_cookie,stun,discord_ip_discovery".to_string(),
        );
        args.push("--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2".to_string());
    }

    args
}

fn push_tls_youtube_desync(args: &mut Vec<String>, strategy: StrategyId) {
    match strategy {
        StrategyId::Preset2 | StrategyId::Alt5 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=11:tls_mod=rnd,dupsid,sni=www.google.com"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=1,midsld".to_string());
        }
        StrategyId::Alt2 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_md5:tcp_seq=-10000:repeats=6:tls_mod=rnd,dupsid,sni=www.google.com"
                    .to_string(),
            );
            args.push(
                "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                    .to_string(),
            );
        }
        StrategyId::Alt3 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:repeats=6:tls_mod=rnd,dupsid,sni=www.google.com"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=1,midsld".to_string());
        }
        StrategyId::Alt4 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_seq=-10000:repeats=6:tls_mod=rnd,dupsid,sni=www.google.com"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=1,midsld".to_string());
        }
        StrategyId::Alt6 => {
            args.push("--lua-desync=multidisorder:pos=1,midsld".to_string());
        }
    }
}

fn push_tls_general_desync(args: &mut Vec<String>, strategy: StrategyId) {
    match strategy {
        StrategyId::Preset2 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_md5:tcp_seq=-10000:repeats=6"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=midsld".to_string());
        }
        StrategyId::Alt2 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_md5:tcp_seq=-10000:repeats=6"
                    .to_string(),
            );
            args.push(
                "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                    .to_string(),
            );
        }
        StrategyId::Alt3 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:repeats=6"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=midsld".to_string());
        }
        StrategyId::Alt4 => {
            args.push("--lua-desync=fake:blob=fake_default_tls:tcp_seq=-10000:repeats=6".to_string());
            args.push("--lua-desync=multidisorder:pos=midsld".to_string());
        }
        StrategyId::Alt5 => {
            args.push(
                "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=11:tls_mod=rnd,dupsid,sni=www.google.com"
                    .to_string(),
            );
            args.push("--lua-desync=multidisorder:pos=1,midsld".to_string());
        }
        StrategyId::Alt6 => {
            args.push("--lua-desync=multidisorder:pos=midsld".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn preset2_extended_matches_official_example_sections() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            strategy_id: StrategyId::Preset2,
            driver_mode: DriverMode::Extended,
            use_youtube_hostlist: true,
            ..Settings::default()
        };

        let args = build_winws2_args(&dir, &settings);
        assert_eq!(args[0], "--wf-tcp-out=80,443");
        assert!(args.iter().any(|a| a.contains("zapret-lib.lua")));
        assert!(args.iter().any(|a| a.contains("zapret-antidpi.lua")));
        assert!(args.iter().any(|a| a.contains("quic_initial_www_google_com.bin")));
        assert!(args.iter().any(|a| a.contains("windivert_part.discord_media.txt")));
        assert!(args.iter().any(|a| a.contains("windivert_part.stun.txt")));
        assert!(args.iter().any(|a| a.contains("windivert_part.wireguard.txt")));
        assert!(args.iter().any(|a| a.contains("windivert_part.quic_initial_ietf.txt")));
        assert!(args.iter().any(|a| a == "--filter-l7=wireguard,stun,discord"));
        assert!(args
            .iter()
            .any(|a| a == "--lua-desync=fake:blob=fake_default_tls:tcp_md5:repeats=11:tls_mod=rnd,dupsid,sni=www.google.com"));
        assert!(args
            .iter()
            .any(|a| a == "--lua-desync=fake:blob=fake_default_tls:tcp_md5:tcp_seq=-10000:repeats=6"));
    }

    #[test]
    fn tcp_only_mode_omits_quic_and_voice_when_game_filter_off() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            strategy_id: StrategyId::Alt3,
            driver_mode: DriverMode::Tcp,
            game_filter: false,
            use_youtube_hostlist: false,
            ..Settings::default()
        };

        let args = build_winws2_args(&dir, &settings);
        assert!(!args.iter().any(|a| a.contains("quic")));
        assert!(!args.iter().any(|a| a.contains("wireguard")));
        assert!(!args.iter().any(|a| a.starts_with("--hostlist=")));
    }

    #[test]
    fn game_filter_enables_udp_voice_in_balanced_mode() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            driver_mode: DriverMode::Balanced,
            game_filter: true,
            ..Settings::default()
        };

        let args = build_winws2_args(&dir, &settings);
        assert!(args.iter().any(|a| a == "--filter-l7=wireguard,stun,discord"));
        assert!(args.iter().any(|a| a.contains("windivert_part.discord_media.txt")));
    }

    #[test]
    fn all_strategies_build_valid_args() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        for id in StrategyId::ALL {
            let settings = Settings {
                strategy_id: id,
                ..Settings::default()
            };
            let args = build_winws2_args(&dir, &settings);
            assert!(args.len() >= 15);
            assert_eq!(args[0], "--wf-tcp-out=80,443");
        }
    }

    #[test]
    fn strips_verbatim_windows_prefix() {
        let p = Path::new(r"\\?\C:\Program Files\Nox\engine\winws2.exe");
        assert_eq!(clean_win_path(p), r"C:\Program Files\Nox\engine\winws2.exe");
    }
}
