use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------- настройки ----------

/// Уведомления на ПК: всегда, только когда окно скрыто или не в фокусе, выключены.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PcMode {
    #[default]
    Always,
    WhenHidden,
    Off,
}

/// `notifications.approvals` в `desk.config.json`: `{ "pc": "always|when_hidden|off", "phone": "on|off" }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ApprovalsConfig {
    pub pc: PcMode,
    /// Push с кнопками на телефон; выключено — прежний push «Claude ждёт» (без кнопок, раз в минуту на сессию).
    pub phone: bool,
}

impl Default for ApprovalsConfig {
    fn default() -> Self {
        ApprovalsConfig { pc: PcMode::Always, phone: true }
    }
}

impl ApprovalsConfig {
    pub fn from_config(v: &Value) -> ApprovalsConfig {
        let pc = v.get("pc").cloned().and_then(|p| serde_json::from_value(p).ok()).unwrap_or_default();
        let phone = match v.get("phone") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !matches!(s.as_str(), "off" | "false" | "no"),
            _ => true,
        };
        ApprovalsConfig { pc, phone }
    }
}
