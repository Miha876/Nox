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
    /// Только TCP 80,443 (HTTP и TLS).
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
}
