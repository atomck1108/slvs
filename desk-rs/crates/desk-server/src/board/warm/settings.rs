use std::path::Path;
use std::time::Duration;

use serde_json::Value;

/// Ключи записи проекта, которые читаются на лету (перезапуск не нужен).
pub const LIVE_KEYS: [&str; 5] = ["warmBuild", "prepareCommands", "prepareTimeoutSecs", "warmCacheMaxGb", super::setup::LIVE_KEY];

#[derive(Debug, Clone, PartialEq)]
pub struct WarmSettings {
    /// `warmBuild: "auto"` — окружение и копии кэшей.
    pub auto: bool,
    pub prepare: Vec<String>,
    pub prepare_timeout: Duration,
    pub cache_max_bytes: u64,
    /// Сколько можно занять копиями без reflink, не опустив свободное место диска ниже порога
    /// (`disk.rs`, `minFreeGb`). Не из записи проекта: считается перед прогревом.
    pub free_budget: u64,
}

impl Default for WarmSettings {
    fn default() -> Self {
        WarmSettings { auto: true, prepare: vec![], prepare_timeout: Duration::from_secs(600), cache_max_bytes: 20 << 30, free_budget: u64::MAX }
    }
}

impl WarmSettings {
    /// Предел одной копии: потолок кэша проекта и свободное место.
    pub(super) fn copy_budget(&self) -> u64 {
        self.cache_max_bytes.min(self.free_budget)
    }

    pub fn from_entry(v: &Value) -> WarmSettings {
        let d = WarmSettings::default();
        WarmSettings {
            auto: v.get("warmBuild").and_then(Value::as_str) != Some("off"),
            prepare: v
                .get("prepareCommands")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default(),
            prepare_timeout: v.get("prepareTimeoutSecs").and_then(Value::as_u64).map(|s| Duration::from_secs(s.clamp(10, 3600))).unwrap_or(d.prepare_timeout),
            cache_max_bytes: v.get("warmCacheMaxGb").and_then(Value::as_f64).filter(|g| g.is_finite() && *g >= 0.0).map(|g| (g * (1u64 << 30) as f64) as u64).unwrap_or(d.cache_max_bytes),
            free_budget: d.free_budget,
        }
    }
}

/// Настройки прогрева проекта из хранилища (читаются при каждом запуске агента).
pub fn settings(data_dir: &Path, pid: &str) -> WarmSettings {
    crate::project_store::stored_project(data_dir, pid)
        .map(|p| WarmSettings::from_entry(&p))
        .unwrap_or_default()
}
