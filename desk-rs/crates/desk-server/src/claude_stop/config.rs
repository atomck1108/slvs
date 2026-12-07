//! Настройки остановки Claude (`limits.claude` в `desk.config.json`).

use serde_json::Value;

pub(super) const DEFAULT_CONTINUE: &str = "Лимит сброшен — продолжай с того места, где остановился.";

/// Ключ `limits.claude` в `desk.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopConfig {
    /// `false` или `stopAt: 0` — не останавливать.
    pub enabled: bool,
    /// Порог в процентах любого окна (`stopAt`, по умолчанию 95).
    pub stop_at: u32,
    /// Модель, на которую чат переключается сам, если Claude остановлен (`fallbackModel`). Без неё —
    /// только кнопка «Сменить модель».
    pub fallback_model: Option<String>,
    /// Модель новых и продолженных агентов agtx, пока Claude остановлен (`agtxFallbackModel`,
    /// `task_models.rs`). Без неё агенты ждут сброса.
    pub agtx_fallback_model: Option<String>,
    /// Как часто спрашивать CLIProxy, когда Claude никто не гоняет (`pollSeconds`, по умолчанию 180).
    pub poll_secs: u64,
    /// Продолжать остановленные чаты и агентов после сброса (`autoResume`, по умолчанию да).
    pub auto_resume: bool,
    /// Что написать прерванному чату (`continueText`).
    pub continue_text: String,
    /// Пауза между продолжениями, с (`resumeGapSeconds`, по умолчанию 25).
    pub resume_gap_secs: u64,
}

impl Default for StopConfig {
    fn default() -> Self {
        StopConfig {
            enabled: true,
            stop_at: 95,
            fallback_model: None,
            agtx_fallback_model: None,
            poll_secs: 180,
            auto_resume: true,
            continue_text: DEFAULT_CONTINUE.into(),
            resume_gap_secs: 25,
        }
    }
}

impl StopConfig {
    pub fn from_config(v: &Value) -> StopConfig {
        let d = StopConfig::default();
        let stop_at = match v.get("stopAt") {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(95.0).round().clamp(0.0, 100.0) as u32,
            Some(Value::Bool(false)) | Some(Value::Null) => 0,
            _ => d.stop_at,
        };
        let str_of = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let secs = |k: &str, def: u64, min: u64| v.get(k).and_then(Value::as_u64).map(|n| n.max(min)).unwrap_or(def);
        StopConfig {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true) && stop_at > 0,
            stop_at,
            fallback_model: str_of("fallbackModel"),
            agtx_fallback_model: str_of("agtxFallbackModel"),
            poll_secs: secs("pollSeconds", d.poll_secs, 30),
            auto_resume: v.get("autoResume").and_then(Value::as_bool).unwrap_or(true),
            continue_text: str_of("continueText").unwrap_or(d.continue_text),
            resume_gap_secs: secs("resumeGapSeconds", d.resume_gap_secs, 0),
        }
    }
}
