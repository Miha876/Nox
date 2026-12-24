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
    "files/ACTIVE_DISCORD_UDP.bin",
    "files/tls_clienthello_www_google_com.bin",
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
    let include_udp_extended =
        matches!(settings.driver_mode, DriverMode::Extended) || settings.game_filter;
    let use_flowseal_discord_voice = settings.discord_voice_flowseal;

    let lua_lib = engine_file_arg(engine_dir, &["lua", "zapret-lib.lua"]);
    let lua_antidpi = engine_file_arg(engine_dir, &["lua", "zapret-antidpi.lua"]);
    let blob_quic_google = engine_file_arg(engine_dir, &["files", "quic_initial_www_google_com.bin"]);
    let blob_active_discord = engine_file_arg(engine_dir, &["files", "ACTIVE_DISCORD_UDP.bin"]);
    let blob_tls_google =
        engine_file_arg(engine_dir, &["files", "tls_clienthello_www_google_com.bin"]);
    let hostlist_youtube = engine_file_arg(engine_dir, &["files", "list-youtube.txt"]);

    let mut args = vec![if use_flowseal_discord_voice {
        "--wf-tcp-out=80,443,2053,2083,2087,2096,8443".to_string()
    } else {
        "--wf-tcp-out=80,443".to_string()
    }];

    // Независимое явное исключение для Discord Voice · Flowseal, включая базовый TCP-режим.
    if use_flowseal_discord_voice {
        args.push("--wf-udp-out=19294-19344,50000-50100".to_string());
    }

    args.push(format!("--lua-init=@{lua_lib}"));
    args.push(format!("--lua-init=@{lua_antidpi}"));
    args.push("--lua-init=fake_default_tls = tls_mod(fake_default_tls,'rnd,rndsni')".to_string());

    if include_quic {
        args.push(format!("--blob=quic_google:@{blob_quic_google}"));
    }

    if use_flowseal_discord_voice {
        args.push(format!("--blob=ACTIVE_DISCORD:@{blob_active_discord}"));
        args.push(format!("--blob=tls_google:@{blob_tls_google}"));
    }

    if include_udp_extended {
        if !use_flowseal_discord_voice {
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
        }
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

    // 5. Discord Voice · Flowseal (независим от driver_mode, game_filter, YouTube hostlist и ALT)
    if use_flowseal_discord_voice {
        // 5a. Discord Voice (Flowseal)
        args.push("--new".to_string());
        args.push("--filter-udp=19294-19344,50000-50100".to_string());
        args.push("--filter-l7=discord,stun".to_string());
        args.push("--payload=discord_ip_discovery,stun".to_string());
        args.push("--lua-desync=fake:blob=ACTIVE_DISCORD:repeats=6".to_string());

        // 5b. Discord Media (Flowseal)
        args.push("--new".to_string());
        args.push("--filter-tcp=2053,2083,2087,2096,8443".to_string());
        args.push("--hostlist-domains=discord.media".to_string());
        args.push("--payload=tls_client_hello".to_string());
        args.push(
            "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google".to_string(),
        );
    }

    // 6. WireGuard / штатный UDP-профиль (только при Extended или game_filter)
    if include_udp_extended {
        if use_flowseal_discord_voice {
            // WireGuard отдельно, без дублирования Discord Voice / STUN
            args.push("--new".to_string());
            args.push("--filter-l7=wireguard".to_string());
            args.push("--payload=wireguard_initiation,wireguard_cookie".to_string());
            args.push(
                "--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2".to_string(),
            );
        } else {
            args.push("--new".to_string());
            args.push("--filter-l7=wireguard,stun,discord".to_string());
            args.push(
                "--payload=wireguard_initiation,wireguard_cookie,stun,discord_ip_discovery"
                    .to_string(),
            );
            args.push(
                "--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2".to_string(),
            );
        }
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
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[derive(Debug, PartialEq, Eq)]
    enum ProfileKind {
        Http,
        TlsYoutube,
        TlsGeneral,
        QuicYoutube,
        QuicGeneral,
        DiscordVoiceFlowseal,
        DiscordMediaFlowseal,
        WireGuardOnly,
        LegacyUdpCombined,
    }

    fn split_global_and_profiles(args: &[String]) -> (&[String], Vec<&[String]>) {
        let first_profile_idx = args
            .iter()
            .position(|a| a == "--filter-tcp=80")
            .expect("HTTP profile must start with --filter-tcp=80");
        let global = &args[..first_profile_idx];
        let profiles = args[first_profile_idx..]
            .split(|a| a == "--new")
            .collect();
        (global, profiles)
    }

    fn expected_http_profile(strategy: StrategyId) -> Vec<String> {
        let mut profile = vec![
            "--filter-tcp=80".to_string(),
            "--filter-l7=http".to_string(),
            "--out-range=-d10".to_string(),
            "--payload=http_req".to_string(),
        ];
        match strategy {
            StrategyId::Alt3 | StrategyId::Alt4 => {
                profile.push(
                    "--lua-desync=fake:blob=fake_default_http:ip_autottl=-2,3-20:ip6_autottl=-2,3-20"
                        .to_string(),
                );
                profile.push(
                    "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20".to_string(),
                );
            }
            StrategyId::Alt6 => {
                profile.push(
                    "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                        .to_string(),
                );
            }
            StrategyId::Preset2 | StrategyId::Alt2 | StrategyId::Alt5 => {
                profile.push(
                    "--lua-desync=fake:blob=fake_default_http:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                        .to_string(),
                );
                profile.push(
                    "--lua-desync=fakedsplit:ip_autottl=-2,3-20:ip6_autottl=-2,3-20:tcp_md5"
                        .to_string(),
                );
            }
        }
        profile
    }

    fn classify_profile(
        profile: &[String],
        strategy: StrategyId,
        hostlist_arg: &str,
    ) -> ProfileKind {
        let quic_repeats = if matches!(strategy, StrategyId::Alt6) {
            2
        } else {
            11
        };

        let expected_http = expected_http_profile(strategy);

        let mut expected_yt_tls = vec![
            "--filter-tcp=443".to_string(),
            "--filter-l7=tls".to_string(),
            hostlist_arg.to_string(),
            "--out-range=-d10".to_string(),
            "--payload=tls_client_hello".to_string(),
        ];
        push_tls_youtube_desync(&mut expected_yt_tls, strategy);

        let mut expected_general_tls = vec![
            "--filter-tcp=443".to_string(),
            "--filter-l7=tls".to_string(),
            "--out-range=-d10".to_string(),
            "--payload=tls_client_hello".to_string(),
        ];
        push_tls_general_desync(&mut expected_general_tls, strategy);

        let expected_quic_yt = vec![
            "--filter-udp=443".to_string(),
            "--filter-l7=quic".to_string(),
            hostlist_arg.to_string(),
            "--payload=quic_initial".to_string(),
            format!("--lua-desync=fake:blob=quic_google:repeats={quic_repeats}"),
        ];

        let expected_quic_general = vec![
            "--filter-udp=443".to_string(),
            "--filter-l7=quic".to_string(),
            "--payload=quic_initial".to_string(),
            format!("--lua-desync=fake:blob=fake_default_quic:repeats={quic_repeats}"),
        ];

        if profile == expected_http.as_slice() {
            ProfileKind::Http
        } else if profile == expected_yt_tls.as_slice() {
            ProfileKind::TlsYoutube
        } else if profile == expected_general_tls.as_slice() {
            ProfileKind::TlsGeneral
        } else if profile == expected_quic_yt.as_slice() {
            ProfileKind::QuicYoutube
        } else if profile == expected_quic_general.as_slice() {
            ProfileKind::QuicGeneral
        } else if profile
            == [
                "--filter-udp=19294-19344,50000-50100",
                "--filter-l7=discord,stun",
                "--payload=discord_ip_discovery,stun",
                "--lua-desync=fake:blob=ACTIVE_DISCORD:repeats=6",
            ]
            .as_slice()
        {
            ProfileKind::DiscordVoiceFlowseal
        } else if profile
            == [
                "--filter-tcp=2053,2083,2087,2096,8443",
                "--hostlist-domains=discord.media",
                "--payload=tls_client_hello",
                "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google",
            ]
            .as_slice()
        {
            ProfileKind::DiscordMediaFlowseal
        } else if profile
            == [
                "--filter-l7=wireguard",
                "--payload=wireguard_initiation,wireguard_cookie",
                "--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2",
            ]
            .as_slice()
        {
            ProfileKind::WireGuardOnly
        } else if profile
            == [
                "--filter-l7=wireguard,stun,discord",
                "--payload=wireguard_initiation,wireguard_cookie,stun,discord_ip_discovery",
                "--lua-desync=fake:blob=0x00000000000000000000000000000000:repeats=2",
            ]
            .as_slice()
        {
            ProfileKind::LegacyUdpCombined
        } else {
            panic!("unexpected profile for {strategy:?}: {profile:?}");
        }
    }

    #[test]
    fn preset2_extended_matches_official_example_sections() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            strategy_id: StrategyId::Preset2,
            driver_mode: DriverMode::Extended,
            use_youtube_hostlist: true,
            discord_voice_flowseal: false,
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
    fn tcp_only_mode_omits_quic_and_voice_when_game_filter_and_flowseal_off() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            strategy_id: StrategyId::Alt3,
            driver_mode: DriverMode::Tcp,
            game_filter: false,
            use_youtube_hostlist: false,
            discord_voice_flowseal: false,
            ..Settings::default()
        };

        let args = build_winws2_args(&dir, &settings);
        assert_eq!(args[0], "--wf-tcp-out=80,443");
        assert!(!args.iter().any(|a| a.starts_with("--wf-udp-out=")));
        assert!(!args.iter().any(|a| a.contains("quic")));
        assert!(!args.iter().any(|a| a.contains("wireguard")));
        assert!(!args.iter().any(|a| a.contains("discord")));
        assert!(!args.iter().any(|a| a.starts_with("--hostlist=")));
    }

    #[test]
    fn game_filter_enables_udp_voice_in_balanced_mode() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let settings = Settings {
            driver_mode: DriverMode::Balanced,
            game_filter: true,
            discord_voice_flowseal: false,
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
                discord_voice_flowseal: false,
                ..Settings::default()
            };
            let args = build_winws2_args(&dir, &settings);
            assert!(args.len() >= 15);
            assert_eq!(args[0], "--wf-tcp-out=80,443");
        }
    }

    #[test]
    fn required_engine_files_include_flowseal_blobs() {
        assert!(REQUIRED_ENGINE_FILES.contains(&"files/ACTIVE_DISCORD_UDP.bin"));
        assert!(REQUIRED_ENGINE_FILES.contains(&"files/tls_clienthello_www_google_com.bin"));
    }

    #[test]
    fn flowseal_flag_always_adds_discord_groups_without_wireguard_when_udp_disabled() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let expected_active_blob = format!(
            "--blob=ACTIVE_DISCORD:@{}",
            engine_file_arg(&dir, &["files", "ACTIVE_DISCORD_UDP.bin"])
        );
        let expected_tls_blob = format!(
            "--blob=tls_google:@{}",
            engine_file_arg(&dir, &["files", "tls_clienthello_www_google_com.bin"])
        );

        for (driver_mode, expect_quic) in [(DriverMode::Balanced, true), (DriverMode::Tcp, false)] {
            for id in StrategyId::ALL {
                let settings = Settings {
                    strategy_id: id,
                    driver_mode,
                    game_filter: false,
                    use_youtube_hostlist: false,
                    discord_voice_flowseal: true,
                    ..Settings::default()
                };

                let args = build_winws2_args(&dir, &settings);
                assert_eq!(args[0], "--wf-tcp-out=80,443,2053,2083,2087,2096,8443");
                assert_eq!(args[1], "--wf-udp-out=19294-19344,50000-50100");
                assert!(args.contains(&expected_active_blob));
                assert!(args.contains(&expected_tls_blob));

                // Discord Voice и Discord Media добавляются даже в TCP-режиме при game_filter=false
                assert!(args.windows(5).any(|w| {
                    w == [
                        "--new",
                        "--filter-udp=19294-19344,50000-50100",
                        "--filter-l7=discord,stun",
                        "--payload=discord_ip_discovery,stun",
                        "--lua-desync=fake:blob=ACTIVE_DISCORD:repeats=6",
                    ]
                    .as_slice()
                }));
                assert!(args.windows(5).any(|w| {
                    w == [
                        "--new",
                        "--filter-tcp=2053,2083,2087,2096,8443",
                        "--hostlist-domains=discord.media",
                        "--payload=tls_client_hello",
                        "--lua-desync=multisplit:pos=1:seqovl=681:seqovl_pattern=tls_google",
                    ]
                    .as_slice()
                }));

                // WireGuard и старые голосовые raw-фильтры НЕ добавляются без Extended/game_filter
                assert!(!args.iter().any(|a| a.contains("wireguard")));
                assert!(!args.iter().any(|a| a.contains("windivert_part.discord_media.txt")));
                assert!(!args.iter().any(|a| a.contains("windivert_part.stun.txt")));
                assert!(!args.iter().any(|a| a == "--filter-l7=wireguard,stun,discord"));

                // QUIC зависит только от driver_mode
                assert_eq!(
                    args.iter().any(|a| a.contains("windivert_part.quic_initial_ietf.txt")),
                    expect_quic
                );
                assert_eq!(args.iter().any(|a| a == "--filter-udp=443"), expect_quic);
                assert_eq!(
                    args.iter().any(|a| a.contains("quic_initial_www_google_com.bin")),
                    expect_quic
                );
            }
        }
    }

    #[test]
    fn full_144_combinations_matrix_verifies_flag_independence_order_and_uniqueness() {
        let dir = PathBuf::from(r"C:\Program Files\Nox\engine");
        let expected_quic_blob = format!(
            "--blob=quic_google:@{}",
            engine_file_arg(&dir, &["files", "quic_initial_www_google_com.bin"])
        );
        let expected_active_blob = format!(
            "--blob=ACTIVE_DISCORD:@{}",
            engine_file_arg(&dir, &["files", "ACTIVE_DISCORD_UDP.bin"])
        );
        let expected_tls_blob = format!(
            "--blob=tls_google:@{}",
            engine_file_arg(&dir, &["files", "tls_clienthello_www_google_com.bin"])
        );
        let expected_hostlist_arg = format!(
            "--hostlist={}",
            engine_file_arg(&dir, &["files", "list-youtube.txt"])
        );
        let expected_quic_raw = format!(
            "--wf-raw-part=@{}",
            engine_file_arg(
                &dir,
                &["windivert.filter", "windivert_part.quic_initial_ietf.txt"]
            )
        );
        let expected_wg_raw = format!(
            "--wf-raw-part=@{}",
            engine_file_arg(&dir, &["windivert.filter", "windivert_part.wireguard.txt"])
        );
        let expected_legacy_discord_raw = format!(
            "--wf-raw-part=@{}",
            engine_file_arg(
                &dir,
                &["windivert.filter", "windivert_part.discord_media.txt"]
            )
        );
        let expected_legacy_stun_raw = format!(
            "--wf-raw-part=@{}",
            engine_file_arg(&dir, &["windivert.filter", "windivert_part.stun.txt"])
        );

        let driver_modes = [DriverMode::Balanced, DriverMode::Tcp, DriverMode::Extended];
        let mut checked_combinations = 0usize;

        for strategy_id in StrategyId::ALL {
            for driver_mode in driver_modes {
                for game_filter in [false, true] {
                    for use_youtube_hostlist in [false, true] {
                        for discord_voice_flowseal in [false, true] {
                            checked_combinations += 1;
                            let ctx = format!(
                                "strategy={strategy_id:?}, mode={driver_mode:?}, game_filter={game_filter}, yt={use_youtube_hostlist}, flowseal={discord_voice_flowseal}"
                            );
                            let settings = Settings {
                                strategy_id,
                                driver_mode,
                                game_filter,
                                use_youtube_hostlist,
                                discord_voice_flowseal,
                                ..Settings::default()
                            };

                            let args = build_winws2_args(&dir, &settings);
                            let (global_args, profiles) = split_global_and_profiles(&args);

                            let expect_quic = !matches!(driver_mode, DriverMode::Tcp);
                            let expect_wireguard =
                                matches!(driver_mode, DriverMode::Extended) || game_filter;
                            let expect_legacy_voice = expect_wireguard && !discord_voice_flowseal;

                            // 1. Отсутствие дублей в глобальных аргументах и профилях
                            assert!(
                                !global_args.iter().any(|a| a == "--new"),
                                "unexpected --new in global args for {ctx}"
                            );
                            let mut seen_global = HashSet::new();
                            for arg in global_args {
                                assert!(
                                    seen_global.insert(arg.as_str()),
                                    "duplicate global arg `{arg}` for {ctx}"
                                );
                            }
                            assert_eq!(
                                args.iter().filter(|a| a.starts_with("--wf-tcp-out=")).count(),
                                1,
                                "expected single --wf-tcp-out for {ctx}"
                            );
                            assert_eq!(
                                args.iter().filter(|a| a.starts_with("--wf-udp-out=")).count(),
                                usize::from(discord_voice_flowseal),
                                "unexpected --wf-udp-out count for {ctx}"
                            );

                            let mut seen_profiles: HashSet<&[String]> = HashSet::new();
                            for (idx, profile) in profiles.iter().enumerate() {
                                assert!(!profile.is_empty(), "empty profile #{idx} for {ctx}");
                                let mut seen_in_profile = HashSet::new();
                                for arg in *profile {
                                    assert!(
                                        seen_in_profile.insert(arg.as_str()),
                                        "duplicate arg `{arg}` in profile #{idx} for {ctx}"
                                    );
                                }
                                assert!(
                                    seen_profiles.insert(*profile),
                                    "duplicate profile block #{idx} for {ctx}"
                                );
                            }

                            // 2. Глобальные аргументы: TCP/UDP out, blobs, WinDivert raw parts
                            if discord_voice_flowseal {
                                assert_eq!(
                                    args[0],
                                    "--wf-tcp-out=80,443,2053,2083,2087,2096,8443",
                                    "wrong --wf-tcp-out for {ctx}"
                                );
                                assert_eq!(
                                    args[1], "--wf-udp-out=19294-19344,50000-50100",
                                    "wrong --wf-udp-out for {ctx}"
                                );
                            } else {
                                assert_eq!(
                                    args[0], "--wf-tcp-out=80,443",
                                    "wrong --wf-tcp-out for {ctx}"
                                );
                            }

                            assert_eq!(
                                global_args.contains(&expected_quic_blob),
                                expect_quic,
                                "quic blob mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_active_blob),
                                discord_voice_flowseal,
                                "ACTIVE_DISCORD blob mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_tls_blob),
                                discord_voice_flowseal,
                                "tls_google blob mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_quic_raw),
                                expect_quic,
                                "quic raw-part mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_wg_raw),
                                expect_wireguard,
                                "wireguard raw-part mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_legacy_discord_raw),
                                expect_legacy_voice,
                                "legacy discord_media raw-part mismatch for {ctx}"
                            );
                            assert_eq!(
                                global_args.contains(&expected_legacy_stun_raw),
                                expect_legacy_voice,
                                "legacy stun raw-part mismatch for {ctx}"
                            );

                            // 3. Строгий порядок и состав всех профилей (HTTP / YouTube / TLS / QUIC / Discord / WireGuard)
                            let actual_order: Vec<ProfileKind> = profiles
                                .iter()
                                .map(|p| classify_profile(p, strategy_id, &expected_hostlist_arg))
                                .collect();

                            let mut expected_order = vec![ProfileKind::Http];
                            if use_youtube_hostlist {
                                expected_order.push(ProfileKind::TlsYoutube);
                            }
                            expected_order.push(ProfileKind::TlsGeneral);
                            if expect_quic {
                                if use_youtube_hostlist {
                                    expected_order.push(ProfileKind::QuicYoutube);
                                }
                                expected_order.push(ProfileKind::QuicGeneral);
                            }
                            if discord_voice_flowseal {
                                expected_order.push(ProfileKind::DiscordVoiceFlowseal);
                                expected_order.push(ProfileKind::DiscordMediaFlowseal);
                            }
                            if expect_wireguard {
                                if discord_voice_flowseal {
                                    expected_order.push(ProfileKind::WireGuardOnly);
                                } else {
                                    expected_order.push(ProfileKind::LegacyUdpCombined);
                                }
                            }

                            assert_eq!(
                                actual_order, expected_order,
                                "profile order/composition mismatch for {ctx}"
                            );

                            // 4. Явные проверки отсутствия лишних аргументов по доменам
                            let expected_hostlist_count = if use_youtube_hostlist {
                                1 + usize::from(expect_quic)
                            } else {
                                0
                            };
                            assert_eq!(
                                args.iter()
                                    .filter(|a| a.as_str() == expected_hostlist_arg)
                                    .count(),
                                expected_hostlist_count,
                                "YouTube hostlist count mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a.contains("quic")),
                                expect_quic,
                                "QUIC presence mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a.contains("wireguard")),
                                expect_wireguard,
                                "WireGuard presence mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a == "--hostlist-domains=discord.media"),
                                discord_voice_flowseal,
                                "Discord Media presence mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a == "--filter-l7=discord,stun"),
                                discord_voice_flowseal,
                                "Discord Voice Flowseal presence mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a == "--filter-l7=wireguard,stun,discord"),
                                expect_legacy_voice,
                                "Legacy combined UDP profile presence mismatch for {ctx}"
                            );
                            assert_eq!(
                                args.iter().any(|a| a == "--filter-l7=wireguard"),
                                expect_wireguard && discord_voice_flowseal,
                                "Separate WireGuard profile presence mismatch for {ctx}"
                            );
                        }
                    }
                }
            }
        }

        assert_eq!(checked_combinations, 144);

        // 5. Парные проверки независимости флагов на всех базовых комбинациях
        for strategy_id in StrategyId::ALL {
            for driver_mode in driver_modes {
                for game_filter in [false, true] {
                    for use_youtube_hostlist in [false, true] {
                        let base = Settings {
                            strategy_id,
                            driver_mode,
                            game_filter,
                            use_youtube_hostlist,
                            discord_voice_flowseal: false,
                            ..Settings::default()
                        };
                        let with_flowseal = Settings {
                            discord_voice_flowseal: true,
                            ..base.clone()
                        };

                        let legacy_args = build_winws2_args(&dir, &base);
                        let flowseal_args = build_winws2_args(&dir, &with_flowseal);
                        let (_, legacy_profiles) = split_global_and_profiles(&legacy_args);
                        let (_, flowseal_profiles) = split_global_and_profiles(&flowseal_args);

                        let expect_quic = !matches!(driver_mode, DriverMode::Tcp);
                        let core_count = 2
                            + usize::from(use_youtube_hostlist)
                            + if expect_quic {
                                1 + usize::from(use_youtube_hostlist)
                            } else {
                                0
                            };

                        // Включение discord_voice_flowseal не меняет HTTP/TLS/YouTube/QUIC профили
                        assert_eq!(
                            &flowseal_profiles[..core_count],
                            &legacy_profiles[..core_count]
                        );
                    }
                }

                // Переключение use_youtube_hostlist не меняет глобальные аргументы и не затрагивает Discord/WireGuard
                for game_filter in [false, true] {
                    for discord_voice_flowseal in [false, true] {
                        let without_yt = build_winws2_args(
                            &dir,
                            &Settings {
                                strategy_id,
                                driver_mode,
                                game_filter,
                                use_youtube_hostlist: false,
                                discord_voice_flowseal,
                                ..Settings::default()
                            },
                        );
                        let with_yt = build_winws2_args(
                            &dir,
                            &Settings {
                                strategy_id,
                                driver_mode,
                                game_filter,
                                use_youtube_hostlist: true,
                                discord_voice_flowseal,
                                ..Settings::default()
                            },
                        );
                        let (g_no_yt, p_no_yt) = split_global_and_profiles(&without_yt);
                        let (g_yt, p_yt) = split_global_and_profiles(&with_yt);
                        assert_eq!(g_no_yt, g_yt);
                        let filtered_yt: Vec<&[String]> = p_yt
                            .into_iter()
                            .filter(|p| !p.contains(&expected_hostlist_arg))
                            .collect();
                        assert_eq!(filtered_yt, p_no_yt);
                    }
                }
            }

            // В Extended game_filter не создаёт дублей (результат идентичен при false и true)
            for use_youtube_hostlist in [false, true] {
                for discord_voice_flowseal in [false, true] {
                    let ext_gf_off = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode: DriverMode::Extended,
                            game_filter: false,
                            use_youtube_hostlist,
                            discord_voice_flowseal,
                            ..Settings::default()
                        },
                    );
                    let ext_gf_on = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode: DriverMode::Extended,
                            game_filter: true,
                            use_youtube_hostlist,
                            discord_voice_flowseal,
                            ..Settings::default()
                        },
                    );
                    assert_eq!(ext_gf_off, ext_gf_on);
                }
            }

            // В Balanced/Tcp при flowseal=true переключение game_filter добавляет ровно WireGuard в конец,
            // не затрагивая HTTP/TLS/QUIC и Discord Voice/Media
            for driver_mode in [DriverMode::Balanced, DriverMode::Tcp] {
                for use_youtube_hostlist in [false, true] {
                    let gf_off = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode,
                            game_filter: false,
                            use_youtube_hostlist,
                            discord_voice_flowseal: true,
                            ..Settings::default()
                        },
                    );
                    let gf_on = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode,
                            game_filter: true,
                            use_youtube_hostlist,
                            discord_voice_flowseal: true,
                            ..Settings::default()
                        },
                    );
                    let (_, p_off) = split_global_and_profiles(&gf_off);
                    let (_, p_on) = split_global_and_profiles(&gf_on);
                    assert_eq!(p_on.len(), p_off.len() + 1);
                    assert_eq!(&p_on[..p_off.len()], p_off.as_slice());
                    assert_eq!(
                        classify_profile(
                            p_on[p_off.len()],
                            strategy_id,
                            &expected_hostlist_arg
                        ),
                        ProfileKind::WireGuardOnly
                    );
                }
            }

            // Переключение Balanced <-> Tcp при flowseal=true убирает только QUIC,
            // полностью сохраняя Discord Voice/Media и состояние WireGuard
            for game_filter in [false, true] {
                for use_youtube_hostlist in [false, true] {
                    let balanced = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode: DriverMode::Balanced,
                            game_filter,
                            use_youtube_hostlist,
                            discord_voice_flowseal: true,
                            ..Settings::default()
                        },
                    );
                    let tcp = build_winws2_args(
                        &dir,
                        &Settings {
                            strategy_id,
                            driver_mode: DriverMode::Tcp,
                            game_filter,
                            use_youtube_hostlist,
                            discord_voice_flowseal: true,
                            ..Settings::default()
                        },
                    );
                    let (_, p_balanced) = split_global_and_profiles(&balanced);
                    let (_, p_tcp) = split_global_and_profiles(&tcp);
                    let without_quic: Vec<&[String]> = p_balanced
                        .into_iter()
                        .filter(|p| {
                            !matches!(
                                classify_profile(p, strategy_id, &expected_hostlist_arg),
                                ProfileKind::QuicYoutube | ProfileKind::QuicGeneral
                            )
                        })
                        .collect();
                    assert_eq!(without_quic, p_tcp);
                }
            }
        }
    }

    #[test]
    fn strips_verbatim_windows_prefix() {
        let p = Path::new(r"\\?\C:\Program Files\Nox\engine\winws2.exe");
        assert_eq!(clean_win_path(p), r"C:\Program Files\Nox\engine\winws2.exe");
    }
}
