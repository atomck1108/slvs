//! Провайдеры без денег или квоты: BotHub с балансом ниже нуля (или ниже `bothubUsage.minBalance`),
//! Cursor с исчерпанной квотой, провайдер, у которого в CLIProxy не осталось рабочих учёток.
//!
//! Отметку ставят: сессия Claude Code (ошибка в ходе, `desk_claude::exhaustion`), прослойка BotHub
//! (ответ с `NOT_ENOUGH_TOKENS`/402) и проверка баланса BotHub. Снимают: удачный ответ провайдера
//! (прослойка BotHub, ход с токенами) и баланс выше порога. Пока отметка стоит, модели провайдера в
//! списке недоступны: маршрутизатор, запасная модель остановки Claude и запасная agtx их не берут.
//! Отметки переживают перезапуск: `DATA_DIR/provider-health.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::claude_api::ProviderExhausted;
use crate::models::ModelEntry;

const FILE: &str = "provider-health.json";

/// Маршрут, к которому относится отметка: `bothub`, `cursor`; у подписки Claude — `claude`.
pub fn route_key(model: Option<&str>) -> &'static str {
    match model.and_then(crate::models::route_of) {
        Some(r) => r,
        None if crate::models::is_claude_subscription(model) => "claude",
        None => "other",
    }
}

/// Откуда отметка.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Ошибка запроса (сессия или прослойка).
    Error,
    /// Баланс ниже `minBalance`.
    Balance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    #[serde(flatten)]
    pub info: ProviderExhausted,
    pub source: Source,
}

impl Mark {
    /// «BotHub: баланс исчерпан (ниже нуля)».
    pub fn short(&self) -> String {
        format!("{}: {}", self.info.label, self.info.reason)
    }
}

pub struct ProviderHealth {
    path: PathBuf,
    marks: Mutex<BTreeMap<String, Mark>>,
}

impl ProviderHealth {
    pub fn load(data_dir: &Path) -> ProviderHealth {
        let path = data_dir.join(FILE);
        let marks = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        ProviderHealth { path, marks: Mutex::new(marks) }
    }

    fn save(&self, marks: &BTreeMap<String, Mark>) {
        if let Err(e) = crate::util::write_json_pretty(&self.path, marks) {
            tracing::warn!("не записать {}: {e:#}", self.path.display());
        }
    }

    /// Поставить отметку. `true` — её не было (или поменялась причина).
    pub fn mark(&self, info: ProviderExhausted, source: Source) -> bool {
        let mut marks = self.marks.lock().unwrap();
        let key = info.provider.clone();
        let changed = marks.get(&key).is_none_or(|m| m.info.kind != info.kind || m.source != source);
        if changed {
            tracing::warn!("провайдер {key} исчерпан: {} ({})", info.reason, info.detail);
            marks.insert(key, Mark { info, source });
            self.save(&marks);
        }
        changed
    }

    /// Снять отметку провайдера. `only` — снять только отметку из этого источника (баланс снимает
    /// только свою: отметку по ошибке снимает удачный запрос). `true` — отметка была.
    pub fn clear(&self, provider: &str, only: Option<Source>) -> bool {
        let mut marks = self.marks.lock().unwrap();
        if marks.get(provider).is_some_and(|m| only.is_none_or(|s| s == m.source)) {
            marks.remove(provider);
            tracing::info!("провайдер {provider} снова работает");
            self.save(&marks);
            return true;
        }
        false
    }

    /// Снять отметки по ошибке старше `mins` минут (переключение моделей пробует провайдера снова).
    /// Возвращает снятые провайдеры.
    pub fn expire_errors(&self, mins: i64, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
        let mut marks = self.marks.lock().unwrap();
        let old: Vec<String> = marks
            .iter()
            .filter(|(_, m)| m.source == Source::Error)
            .filter(|(_, m)| chrono::DateTime::parse_from_rfc3339(&m.info.at).is_ok_and(|at| now - at.with_timezone(&chrono::Utc) > chrono::Duration::minutes(mins)))
            .map(|(k, _)| k.clone())
            .collect();
        if !old.is_empty() {
            for k in &old {
                marks.remove(k);
            }
            tracing::info!("отметка «исчерпан» снята для пробы: {}", old.join(", "));
            self.save(&marks);
        }
        old
    }

    pub fn get(&self, provider: &str) -> Option<Mark> {
        self.marks.lock().unwrap().get(provider).cloned()
    }

    pub fn all(&self) -> Vec<Mark> {
        self.marks.lock().unwrap().values().cloned().collect()
    }

    /// Отметка провайдера этой модели.
    pub fn for_model(&self, model: Option<&str>) -> Option<Mark> {
        self.get(route_key(model))
    }

    /// Пометить модели исчерпанных провайдеров недоступными.
    pub fn annotate(&self, models: &mut [ModelEntry]) {
        let marks = self.marks.lock().unwrap();
        if marks.is_empty() {
            return;
        }
        for m in models.iter_mut() {
            if let Some(mark) = marks.get(route_key(Some(&m.id))) {
                m.exhausted = Some(mark.short());
                m.available = false;
            }
        }
    }
}

/// Уровень баланса BotHub относительно `minBalance`: ниже — исчерпан, ниже двойного — предупредить.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BalanceLevel {
    Ok,
    Warn,
    Low,
}

pub fn balance_level(caps: f64, min_balance: Option<f64>) -> BalanceLevel {
    if caps <= 0.0 {
        return BalanceLevel::Low;
    }
    match min_balance.filter(|m| *m > 0.0) {
        Some(min) if caps < min => BalanceLevel::Low,
        Some(min) if caps < min * 2.0 => BalanceLevel::Warn,
        _ => BalanceLevel::Ok,
    }
}

/// Отметка BotHub по балансу.
pub fn balance_mark(caps: f64, min_balance: Option<f64>) -> ProviderExhausted {
    let reason = if caps <= 0.0 {
        "баланс исчерпан (ниже нуля)".to_string()
    } else {
        format!("баланс {caps:.0} капсов — ниже порога {:.0} (bothubUsage.minBalance)", min_balance.unwrap_or(0.0))
    };
    ProviderExhausted {
        provider: "bothub".into(),
        label: "BotHub".into(),
        kind: "balance".into(),
        reason,
        detail: format!("баланс BotHub: {caps}"),
        at: crate::util::iso_now(),
    }
}

/// Сверить баланс BotHub с порогом: ниже — отметка, выше — снять отметку по балансу.
pub fn apply_balance(health: &ProviderHealth, caps: Option<f64>, min_balance: Option<f64>) -> Option<BalanceLevel> {
    let caps = caps?;
    let level = balance_level(caps, min_balance);
    match level {
        BalanceLevel::Low => {
            health.mark(balance_mark(caps, min_balance), Source::Balance);
        }
        _ => {
            // Положительный баланс выше порога: отметка по балансу снимается, и по ошибке тоже —
            // деньги пополнены.
            health.clear("bothub", None);
        }
    }
    Some(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(provider: &str) -> ProviderExhausted {
        ProviderExhausted {
            provider: provider.into(),
            label: "BotHub".into(),
            kind: "balance".into(),
            reason: "баланс исчерпан (ниже нуля)".into(),
            detail: "NOT_ENOUGH_TOKENS".into(),
            at: "t".into(),
        }
    }

    fn entry(id: &str, provider: &str) -> ModelEntry {
        ModelEntry { id: id.into(), label: None, provider: provider.into(), owned_by: None, accounts: vec![], available: true, source: "proxy".into(), exhausted: None }
    }

    #[test]
    fn marks_models_and_survives_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let h = ProviderHealth::load(tmp.path());
        assert!(h.mark(info("bothub"), Source::Error));
        assert!(!h.mark(info("bothub"), Source::Error));
        let mut models = vec![entry("bothub/claude-opus-5.5", "bothub"), entry("claude-opus-5", "claude"), entry("cursor/gpt-5", "cursor")];
        h.annotate(&mut models);
        assert!(!models[0].available);
        assert_eq!(models[0].exhausted.as_deref(), Some("BotHub: баланс исчерпан (ниже нуля)"));
        assert!(models[1].available && models[2].available);
        let again = ProviderHealth::load(tmp.path());
        assert!(again.for_model(Some("bothub/gpt-5")).is_some());
        assert!(again.for_model(Some("claude-opus-5")).is_none());
        // Баланс снимает только свою отметку… кроме случая, когда деньги пополнены (apply_balance).
        assert!(!again.clear("bothub", Some(Source::Balance)));
        assert!(again.clear("bothub", Some(Source::Error)));
        // Проба: старая отметка по ошибке снимается, по балансу — нет.
        let mut old = info("cursor");
        old.at = "2026-11-14T10:00:00Z".into();
        again.mark(old, Source::Error);
        again.mark(balance_mark(-1.0, None), Source::Balance);
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-14T10:20:00Z").unwrap().with_timezone(&chrono::Utc);
        assert!(again.expire_errors(30, now).is_empty());
        assert_eq!(again.expire_errors(10, now), vec!["cursor".to_string()]);
        assert!(again.get("bothub").is_some());
    }

    #[test]
    fn marks_apikey_fan_without_touching_claude_subscription() {
        let tmp = tempfile::tempdir().unwrap();
        let h = ProviderHealth::load(tmp.path());
        // Отметка маршрута APIKeyFan: подписка Claude остаётся доступной.
        assert_eq!(route_key(Some("apikey-fan/claude-opus-5-5")), "apikey-fan");
        assert_eq!(route_key(Some("claude-opus-5-5")), "claude");
        let mut fan = info("apikey-fan");
        fan.label = "APIKey Fan".into();
        h.mark(fan, Source::Error);
        let mut models = vec![entry("apikey-fan/claude-opus-5-5", "apikey-fan"), entry("claude-opus-5-5", "claude"), entry("apikey-fan/claude-sonnet-5-5", "apikey-fan")];
        h.annotate(&mut models);
        assert!(!models[0].available && !models[2].available);
        assert!(models[1].available, "подписку Claude отметка ключа не гасит");
        // Обратно: отметка подписки не гасит модели ключа.
        assert!(h.clear("apikey-fan", None));
        h.mark(info("claude"), Source::Error);
        let mut models = vec![entry("apikey-fan/claude-opus-5-5", "apikey-fan"), entry("claude-opus-5-5", "claude")];
        h.annotate(&mut models);
        assert!(models[0].available, "модель ключа не зависит от отметки подписки");
        assert!(!models[1].available);
    }

    #[test]
    fn min_balance_guard() {
        assert_eq!(balance_level(-5.0, None), BalanceLevel::Low);
        assert_eq!(balance_level(500.0, None), BalanceLevel::Ok);
        assert_eq!(balance_level(90.0, Some(100.0)), BalanceLevel::Low);
        assert_eq!(balance_level(150.0, Some(100.0)), BalanceLevel::Warn);
        assert_eq!(balance_level(250.0, Some(100.0)), BalanceLevel::Ok);
        let tmp = tempfile::tempdir().unwrap();
        let h = ProviderHealth::load(tmp.path());
        assert_eq!(apply_balance(&h, Some(50.0), Some(100.0)), Some(BalanceLevel::Low));
        assert_eq!(h.get("bothub").unwrap().source, Source::Balance);
        assert_eq!(apply_balance(&h, Some(1000.0), Some(100.0)), Some(BalanceLevel::Ok));
        assert!(h.get("bothub").is_none());
        assert_eq!(apply_balance(&h, None, Some(100.0)), None);
    }
}
