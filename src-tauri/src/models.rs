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
    /// Базовый режим только TCP 80,443 (HTTP и TLS), без QUIC; независимый флаг
    /// `discord_voice_flowseal` добавляет явное исключение для Discord Voice и Discord Media.
    Tcp,
    /// Полный профиль `preset2_example`: TCP 80,443 + QUIC + Discord/STUN/WireGuard.
    Extended,
}

impl DriverMode {
    pub fn label(self) -> &'static str {
        match self {
            DriverMode::Balanced => "TCP 80,443 + QUIC",
            DriverMode::Tcp => "Только TCP 80,443",
            DriverMode::Extended => "TCP + QUIC + UDP (preset2)",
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
    Error,
}

/// Пользовательские настройки клиента.
/// Содержат только безопасные типизированные флаги (без путей и произвольных аргументов).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub strategy_id: StrategyId,
    pub driver_mode: DriverMode,
    pub auto_connect: bool,
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub game_filter: bool,
    pub use_youtube_hostlist: bool,
    /// Независимый профиль Discord Voice · Flowseal (Discord Voice UDP + Discord Media TCP).
    /// При `true` добавляется всегда — независимо от `driver_mode`, `game_filter`,
    /// `use_youtube_hostlist` и выбранной ALT-стратегии (включая базовый TCP-режим),
    /// не активируя WireGuard без `game_filter` или `DriverMode::Extended`.
    #[serde(default)]
    pub discord_voice_flowseal: bool,
    pub onboarding_completed_version: Option<String>,
    pub intro_shown_install_id: Option<String>,
    pub initial_benchmark_completed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            strategy_id: StrategyId::Preset2,
            driver_mode: DriverMode::Balanced,
            auto_connect: false,
            minimize_to_tray: true,
            start_minimized: false,
            game_filter: false,
            use_youtube_hostlist: true,
            discord_voice_flowseal: false,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_has_discord_voice_flowseal_disabled() {
        let settings = Settings::default();
        assert!(!settings.discord_voice_flowseal);
        assert_eq!(settings.strategy_id, StrategyId::Preset2);
        assert_eq!(settings.driver_mode, DriverMode::Balanced);
        assert!(!settings.game_filter);
        assert!(settings.use_youtube_hostlist);
    }

    #[test]
    fn settings_deserialize_defaults_missing_discord_voice_flowseal_to_false() {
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

        let parsed: Settings = serde_json::from_str(legacy_json).expect("legacy settings json");
        assert_eq!(parsed.strategy_id, StrategyId::Alt3);
        assert_eq!(parsed.driver_mode, DriverMode::Extended);
        assert!(parsed.game_filter);
        assert!(!parsed.use_youtube_hostlist);
        assert!(!parsed.discord_voice_flowseal);
    }

    #[test]
    fn settings_roundtrip_with_explicit_struct_literal() {
        let original = Settings {
            strategy_id: StrategyId::Alt5,
            driver_mode: DriverMode::Extended,
            auto_connect: true,
            minimize_to_tray: true,
            start_minimized: false,
            game_filter: true,
            use_youtube_hostlist: true,
            discord_voice_flowseal: true,
            onboarding_completed_version: Some("0.2.2".to_string()),
            intro_shown_install_id: Some("install-2".to_string()),
            initial_benchmark_completed: true,
        };

        let json = serde_json::to_string(&original).expect("serialize settings");
        let decoded: Settings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(decoded, original);
        assert!(decoded.discord_voice_flowseal);
    }
}
