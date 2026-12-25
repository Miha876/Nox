use serde::{Deserialize, Serialize};

/// Поддерживаемые ALT-стратегии на базе официального `preset2_example.cmd` из zapret-win-bundle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyId {
    #[default]
    Preset2,
    Alt2,
    Alt3,
    Alt4,
    Alt5,
    Alt6,
}

impl StrategyId {
    pub const ALL: [StrategyId; 6] = [
        StrategyId::Preset2,
        StrategyId::Alt2,
        StrategyId::Alt3,
        StrategyId::Alt4,
        StrategyId::Alt5,
        StrategyId::Alt6,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            StrategyId::Preset2 => "ALT",
            StrategyId::Alt2 => "ALT 2",
            StrategyId::Alt3 => "ALT 3",
            StrategyId::Alt4 => "ALT 4",
            StrategyId::Alt5 => "ALT 5",
            StrategyId::Alt6 => "ALT 6",
        }
    }

    pub fn id_str(self) -> &'static str {
        match self {
            StrategyId::Preset2 => "preset2",
            StrategyId::Alt2 => "alt2",
            StrategyId::Alt3 => "alt3",
            StrategyId::Alt4 => "alt4",
            StrategyId::Alt5 => "alt5",
            StrategyId::Alt6 => "alt6",
        }
    }

    pub fn from_id_str(s: &str) -> Option<Self> {
        match s {
            "preset2" => Some(StrategyId::Preset2),
            "alt2" => Some(StrategyId::Alt2),
            "alt3" => Some(StrategyId::Alt3),
            "alt4" => Some(StrategyId::Alt4),
            "alt5" => Some(StrategyId::Alt5),
            "alt6" => Some(StrategyId::Alt6),
            _ => None,
        }
    }
}

/// Профиль перехвата WinDivert (определяет штатные фильтры `winws2.exe`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverMode {
    /// TCP 80,443 + QUIC (`windivert_part.quic_initial_ietf.txt`).
    #[default]
    Balanced,
    /// Базовый режим только TCP 80,443 (HTTP и TLS), без QUIC; профиль
    /// Discord Voice · Flowseal (голос и media) встроен всегда.
    Tcp,
    /// Полный профиль `preset2_example`: TCP 80,443 + QUIC + Discord/STUN/WireGuard.
    Extended,
}

impl DriverMode {
    pub fn label(self) -> &'static str {
        match self {
            DriverMode::Balanced => "Стандартный",
            DriverMode::Tcp => "Только сайты",
            DriverMode::Extended => "Полный",
        }
    }
}

/// Текущее состояние локального процесса `winws2.exe`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    #[default]
    Idle,
    Connecting,
    Active,
    Paused,
    Error,
}

/// Тема оформления интерфейса (тёмная или светлая Crystal Lens).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Тёмная",
            ThemeMode::Light => "Светлая",
        }
    }
}

/// Базовый цвет акцента Crystal Lens (оригинальный фиолетовый Nox).
pub const DEFAULT_ACCENT_COLOR: &str = "#8b5cf6";

/// Текущая версия схемы `settings.json`.
pub const SETTINGS_SCHEMA_VERSION: u32 = 2;

fn legacy_schema_version() -> u32 {
    1
}

fn default_accent_color() -> String {
    DEFAULT_ACCENT_COLOR.to_string()
}

/// Строгая проверка hex-цвета акцента (`#RRGGBB` -> строчный `#rrggbb`).
pub fn normalize_accent_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

fn default_true() -> bool {
    true
}

/// Пользовательские настройки клиента.
/// Содержат только безопасные типизированные флаги (без путей и произвольных аргументов).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SettingsWire")]
pub struct Settings {
    pub schema_version: u32,
    pub strategy_id: StrategyId,
    pub driver_mode: DriverMode,
    pub auto_connect: bool,
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub game_filter: bool,
    pub use_youtube_hostlist: bool,
    #[serde(default = "default_true")]
    pub auto_pause_on_vpn: bool,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    pub onboarding_completed_version: Option<String>,
    pub intro_shown_install_id: Option<String>,
    pub initial_benchmark_completed: bool,
}

/// Промежуточная схема десериализации `settings.json` для обратной совместимости с v0.2.2–v0.2.6,
/// где присутствовал флаг `discord_voice_flowseal` или отсутствовал `schema_version`.
/// Сохраняет защиту `deny_unknown_fields`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SettingsWire {
    #[serde(default = "legacy_schema_version")]
    schema_version: u32,
    strategy_id: StrategyId,
    driver_mode: DriverMode,
    auto_connect: bool,
    minimize_to_tray: bool,
    start_minimized: bool,
    game_filter: bool,
    use_youtube_hostlist: bool,
    #[serde(default = "default_true")]
    auto_pause_on_vpn: bool,
    #[serde(default)]
    theme: ThemeMode,
    #[serde(default = "default_accent_color")]
    accent_color: String,
    #[serde(default)]
    #[allow(dead_code)]
    discord_voice_flowseal: bool,
    onboarding_completed_version: Option<String>,
    intro_shown_install_id: Option<String>,
    initial_benchmark_completed: bool,
}

impl Default for SettingsWire {
    fn default() -> Self {
        let d = Settings::default();
        Self {
            schema_version: legacy_schema_version(),
            strategy_id: d.strategy_id,
            driver_mode: d.driver_mode,
            auto_connect: d.auto_connect,
            minimize_to_tray: d.minimize_to_tray,
            start_minimized: d.start_minimized,
            game_filter: d.game_filter,
            use_youtube_hostlist: d.use_youtube_hostlist,
            auto_pause_on_vpn: d.auto_pause_on_vpn,
            theme: d.theme,
            accent_color: d.accent_color,
            discord_voice_flowseal: false,
            onboarding_completed_version: d.onboarding_completed_version,
            intro_shown_install_id: d.intro_shown_install_id,
            initial_benchmark_completed: d.initial_benchmark_completed,
        }
    }
}

impl From<SettingsWire> for Settings {
    fn from(wire: SettingsWire) -> Self {
        // Миграция схем v1 (0.2.1–0.2.6) -> v2 (0.2.7+): сохраняем все значения пользователя.
        let migrated_schema = wire.schema_version.max(SETTINGS_SCHEMA_VERSION);
        Self {
            schema_version: migrated_schema,
            strategy_id: wire.strategy_id,
            driver_mode: wire.driver_mode,
            auto_connect: wire.auto_connect,
            minimize_to_tray: wire.minimize_to_tray,
            start_minimized: wire.start_minimized,
            game_filter: wire.game_filter,
            use_youtube_hostlist: wire.use_youtube_hostlist,
            auto_pause_on_vpn: wire.auto_pause_on_vpn,
            theme: wire.theme,
            accent_color: normalize_accent_color(&wire.accent_color)
                .unwrap_or_else(default_accent_color),
            onboarding_completed_version: wire.onboarding_completed_version,
            intro_shown_install_id: wire.intro_shown_install_id,
            initial_benchmark_completed: wire.initial_benchmark_completed,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            strategy_id: StrategyId::Preset2,
            driver_mode: DriverMode::Balanced,
            auto_connect: false,
            minimize_to_tray: true,
            start_minimized: false,
            game_filter: false,
            use_youtube_hostlist: true,
            auto_pause_on_vpn: true,
            theme: ThemeMode::Dark,
            accent_color: default_accent_color(),
            onboarding_completed_version: None,
            intro_shown_install_id: None,
            initial_benchmark_completed: false,
        }
    }
}

/// Описание стратегии ALT для отображения в интерфейсе.
#[derive(Clone, Debug, Serialize)]
pub struct StrategyInfo {
    pub id: StrategyId,
    pub name: &'static str,
    pub tag: &'static str,
    pub desc: &'static str,
    pub summary: &'static str,
}

/// Запись локального журнала событий.
#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    pub id: u64,
    pub time: String,
    pub category: String,
    pub tag_class: String,
    pub tag_text: String,
    pub message: String,
}

/// Отчёт проверки SHA-256 целостности файлов комплекта `winws2`.
#[derive(Clone, Debug, Serialize)]
pub struct IntegrityReport {
    pub ok: bool,
    pub source: String,
    pub checked_files: usize,
    pub engine_dir: String,
    pub bundle_commit: String,
    pub errors: Vec<String>,
}

/// Категория проверяемой цели для автоподбора стратегий ALT.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetGroup {
    Discord,
    Youtube,
    Google,
    Cloudflare,
    Dns,
}

/// Тип проверки цели (HTTPS с проверкой TLS + ICMP ping, либо только ICMP ping).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    HttpsAndPing,
    PingOnly,
}

/// Результат проверки одной фиксированной цели.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetCheckResult {
    pub key: String,
    pub label: String,
    pub group: TargetGroup,
    pub kind: TargetKind,
    pub url: Option<String>,
    pub host: String,
    pub http_ok: Option<bool>,
    pub http_status: Option<u16>,
    pub http_ms: Option<u32>,
    pub http_error: Option<String>,
    pub ping_ok: bool,
    pub ping_ms: Option<u32>,
    pub ping_error: Option<String>,
}

/// Сводный и детальный результат проверки одной стратегии ALT.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrategyTestResult {
    pub strategy_id: StrategyId,
    pub strategy_name: String,
    pub strategy_tag: String,
    pub engine_started: bool,
    pub engine_error: Option<String>,
    pub discord_ok: u8,
    pub discord_total: u8,
    pub youtube_ok: u8,
    pub youtube_total: u8,
    pub other_http_ok: u8,
    pub other_http_total: u8,
    pub http_ok_total: u8,
    pub http_total: u8,
    pub ping_ok_total: u8,
    pub ping_total: u8,
    pub dns_ping_ok: u8,
    pub dns_ping_total: u8,
    pub avg_priority_http_ms: Option<u32>,
    pub avg_http_ms: Option<u32>,
    pub avg_ping_ms: Option<u32>,
    pub targets: Vec<TargetCheckResult>,
}

/// Живой прогресс последовательного тестирования всех 6 ALT-стратегий.
#[derive(Clone, Debug, Serialize)]
pub struct BenchmarkProgress {
    pub running: bool,
    pub strategy_index: usize,
    pub strategy_total: usize,
    pub current_strategy_id: StrategyId,
    pub current_strategy_name: String,
    pub phase: String,
    pub target_completed: usize,
    pub target_total: usize,
    pub overall_percent: u8,
    pub completed_results: Vec<StrategyTestResult>,
}

/// Итоговый отчёт тестирования стратегий ALT.
#[derive(Clone, Debug, Serialize)]
pub struct BenchmarkReport {
    pub finished_at_ms: u64,
    pub duration_ms: u64,
    pub cancelled: bool,
    pub error: Option<String>,
    pub winner_id: Option<StrategyId>,
    pub winner_name: Option<String>,
    pub applied: bool,
    #[serde(default)]
    pub saved_winner: bool,
    #[serde(default)]
    pub paused_by_vpn: bool,
    pub restored_previous: bool,
    pub previous_strategy_id: StrategyId,
    pub previous_was_active: bool,
    pub total_targets_per_strategy: usize,
    pub https_targets_per_strategy: usize,
    pub ping_targets_per_strategy: usize,
    pub results: Vec<StrategyTestResult>,
}

/// Информация о доступном более новом стабильном релизе Nox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_name: Option<String>,
    pub published_at: Option<String>,
    pub release_url: String,
    #[serde(default)]
    pub installer_url: Option<String>,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
    #[serde(default)]
    pub installer_filename: Option<String>,
    #[serde(default)]
    pub installer_api_sha256: Option<String>,
}

/// Состояние видимости и фокуса главного окна для надёжного показа стартовой заставки.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct WindowDisplayState {
    pub visible: bool,
    pub minimized: bool,
    pub focused: bool,
}

/// Полный снимок состояния приложения для синхронизации UI.
#[derive(Clone, Debug, Serialize)]
pub struct StateSnapshot {
    pub status: EngineStatus,
    pub pid: Option<u32>,
    pub started_at_ms: Option<u64>,
    pub last_error: Option<String>,
    pub last_exit_code: Option<i32>,
    pub is_elevated: bool,
    pub autostart_enabled: bool,
    pub settings: Settings,
    pub integrity_ok: bool,
    pub integrity_summary: String,
    pub engine_dir: String,
    pub app_version: String,
    pub bundle_commit: String,
    pub benchmark_running: bool,
    pub should_show_intro: bool,
    pub should_run_initial_benchmark: bool,
    pub has_benchmark_report: bool,
    pub active_vpn_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_values_are_expected() {
        let settings = Settings::default();
        assert_eq!(settings.strategy_id, StrategyId::Preset2);
        assert_eq!(settings.driver_mode, DriverMode::Balanced);
        assert!(!settings.game_filter);
        assert!(settings.use_youtube_hostlist);
        assert!(settings.auto_pause_on_vpn);
    }

    #[test]
    fn settings_deserialize_v021_without_flowseal_field() {
        let legacy_json = r#"{
            "strategy_id": "alt3",
            "driver_mode": "extended",
            "auto_connect": true,
            "minimize_to_tray": false,
            "start_minimized": true,
            "game_filter": true,
            "use_youtube_hostlist": false,
            "onboarding_completed_version": "0.2.1",
            "intro_shown_install_id": "install-1",
            "initial_benchmark_completed": true
        }"#;

        let parsed: Settings = serde_json::from_str(legacy_json).expect("v0.2.1 settings json");
        assert_eq!(parsed.strategy_id, StrategyId::Alt3);
        assert_eq!(parsed.driver_mode, DriverMode::Extended);
        assert!(parsed.game_filter);
        assert!(!parsed.use_youtube_hostlist);
    }

    #[test]
    fn settings_deserialize_v022_ignores_removed_flowseal_field_and_omits_on_serialize() {
        for flag in ["true", "false"] {
            let v022_json = format!(
                r#"{{
                    "strategy_id": "alt4",
                    "driver_mode": "extended",
                    "auto_connect": true,
                    "minimize_to_tray": true,
                    "start_minimized": false,
                    "game_filter": true,
                    "use_youtube_hostlist": false,
                    "discord_voice_flowseal": {flag},
                    "onboarding_completed_version": "0.2.2",
                    "intro_shown_install_id": "install-2",
                    "initial_benchmark_completed": true
                }}"#
            );

            let parsed: Settings = serde_json::from_str(&v022_json).expect("v0.2.2 settings json");
            assert_eq!(parsed.strategy_id, StrategyId::Alt4);
            assert_eq!(parsed.driver_mode, DriverMode::Extended);
            assert!(parsed.auto_connect);
            assert!(parsed.game_filter);
            assert!(!parsed.use_youtube_hostlist);
            assert!(parsed.auto_pause_on_vpn);
            assert_eq!(
                parsed.onboarding_completed_version.as_deref(),
                Some("0.2.2")
            );
            assert_eq!(parsed.intro_shown_install_id.as_deref(), Some("install-2"));
            assert!(parsed.initial_benchmark_completed);

            let reserialized = serde_json::to_string(&parsed).expect("serialize settings");
            assert!(
                !reserialized.contains("discord_voice_flowseal"),
                "removed field must not be re-serialized"
            );
        }
    }

    #[test]
    fn settings_deserialize_rejects_arbitrary_unknown_fields() {
        let bad_json = r#"{"strategy_id":"preset2","unknown_flag":true}"#;
        assert!(serde_json::from_str::<Settings>(bad_json).is_err());
    }

    #[test]
    fn settings_roundtrip_with_explicit_struct_literal() {
        let original = Settings {
            schema_version: SETTINGS_SCHEMA_VERSION,
            strategy_id: StrategyId::Alt5,
            driver_mode: DriverMode::Extended,
            auto_connect: true,
            minimize_to_tray: true,
            start_minimized: false,
            game_filter: true,
            use_youtube_hostlist: true,
            auto_pause_on_vpn: false,
            theme: ThemeMode::Light,
            accent_color: "#10b981".to_string(),
            onboarding_completed_version: Some("0.2.3".to_string()),
            intro_shown_install_id: Some("install-2".to_string()),
            initial_benchmark_completed: true,
        };

        let json = serde_json::to_string(&original).expect("serialize settings");
        assert!(!json.contains("discord_voice_flowseal"));
        let decoded: Settings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(decoded, original);
    }

    #[test]
    fn normalize_accent_color_validates_strict_hex() {
        assert_eq!(
            normalize_accent_color(" #10B981 "),
            Some("#10b981".to_string())
        );
        assert_eq!(
            normalize_accent_color("#8b5cf6"),
            Some("#8b5cf6".to_string())
        );
        assert!(normalize_accent_color("8b5cf6").is_none());
        assert!(normalize_accent_color("#fff").is_none());
        assert!(normalize_accent_color("#12345g").is_none());
        assert!(normalize_accent_color("red").is_none());
    }

    #[test]
    fn settings_deserialize_v025_defaults_theme_and_accent() {
        let v025_json = r#"{
            "strategy_id": "alt2",
            "driver_mode": "balanced",
            "auto_connect": true,
            "minimize_to_tray": true,
            "start_minimized": false,
            "game_filter": false,
            "use_youtube_hostlist": true,
            "auto_pause_on_vpn": true,
            "onboarding_completed_version": "0.2.5",
            "intro_shown_install_id": "inst-025",
            "initial_benchmark_completed": true
        }"#;
        let parsed: Settings = serde_json::from_str(v025_json).expect("v0.2.5 settings");
        assert_eq!(parsed.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(parsed.theme, ThemeMode::Dark);
        assert_eq!(parsed.accent_color, DEFAULT_ACCENT_COLOR);

        // Некорректный hex в файле настроек безопасно сбрасывается к умолчанию
        let bad_hex = r#"{"strategy_id":"preset2","accent_color":"javascript:alert(1)"}"#;
        let sanitized: Settings = serde_json::from_str(bad_hex).expect("sanitized");
        assert_eq!(sanitized.accent_color, DEFAULT_ACCENT_COLOR);
    }
}
