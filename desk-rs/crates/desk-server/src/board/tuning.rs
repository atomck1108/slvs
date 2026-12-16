//! Настройки проекта, которые берегут токены (хранилище `projects.json`, страница «Настройки
//! проекта»): пробуждение куратора по событиям доски, модель по фазам задачи, знания проекта.
//! Читаются на лету при каждом обращении — правка на странице действует без перезапуска панели.
//!
//! Ключи записи проекта (все необязательны):
//! - `curatorWake: { "debounceSeconds": 10, "fallbackMinutes": 10, "mode": "actionable" }` — сколько
//!   собирать события доски в одно сообщение куратору, через сколько минут тишины проверить, не встал
//!   ли он, и какие события будят его сами (`actionable` — только требующие действия и подписки,
//!   `all` — как раньше: любое при открытых пунктах плана; `wake.rs`);
//! - `phaseModels: { "planning": "auto", "running": "auto", "review": "auto" }` — `auto` (как раньше:
//!   модель задачи на всех фазах), `router` (маршрутизатор решает по фазе и итогам моделей) или id модели;
//! - `knowledge: true | false | { "enabled": true, "summary": false }` — знания проекта в промптах
//!   (по умолчанию включены), `summary` — ещё и короткая выжимка дешёвой моделью;
//! - `promptProfile: "auto" | "short" | "full"` — промпты агентов задач по классу модели
//!   (`prompt_tier.rs`: по умолчанию `auto`, сильным моделям короткие).

use std::time::Duration;

use serde_json::Value;

use crate::Desk;

/// Модель фазы: как раньше, решение маршрутизатора или своя.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PhaseModel {
    #[default]
    Auto,
    Router,
    Model(String),
}

impl PhaseModel {
    fn parse(v: Option<&Value>) -> PhaseModel {
        match v.and_then(Value::as_str).map(str::trim).unwrap_or("") {
            "" | "auto" => PhaseModel::Auto,
            "router" => PhaseModel::Router,
            m => PhaseModel::Model(m.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhaseModels {
    pub planning: PhaseModel,
    pub running: PhaseModel,
    pub review: PhaseModel,
}

impl PhaseModels {
    pub fn for_phase(&self, phase: &str) -> &PhaseModel {
        match phase {
            "planning" => &self.planning,
            "running" => &self.running,
            "review" => &self.review,
            _ => &PhaseModel::Auto,
        }
    }
    pub fn all_auto(&self) -> bool {
        [&self.planning, &self.running, &self.review].iter().all(|m| **m == PhaseModel::Auto)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tuning {
    /// Окно сбора событий доски в одно сообщение куратору; `None` — без очереди (как раньше: заметка
    /// с пробуждением уходит сразу, событие без пробуждения будит куратора тут же).
    pub wake_debounce: Option<Duration>,
    /// Запасная проверка куратора после тишины; `None` — нет.
    pub wake_fallback: Option<Duration>,
    /// Какие события доски будят куратора сами (`wake.rs`).
    pub wake_mode: super::wake::Mode,
    pub phase_models: PhaseModels,
    pub knowledge: bool,
    pub knowledge_summary: bool,
    pub prompt_profile: super::prompt_tier::Profile,
}

/// В тестах очередь и запасной таймер по умолчанию выключены: старые тесты проверяют заметки сразу.
const DEFAULT_DEBOUNCE: Option<u64> = if cfg!(test) { None } else { Some(10) };
const DEFAULT_FALLBACK_MIN: Option<f64> = if cfg!(test) { None } else { Some(10.0) };

impl Default for Tuning {
    fn default() -> Self {
        Tuning::from_entry(&Value::Null)
    }
}

impl Tuning {
    /// Из записи проекта хранилища.
    pub fn from_entry(e: &Value) -> Tuning {
        let w = &e["curatorWake"];
        let debounce = w.get("debounceSeconds").and_then(Value::as_u64).or(DEFAULT_DEBOUNCE).map(|s| Duration::from_secs(s.min(600)));
        let fallback = w
            .get("fallbackMinutes")
            .and_then(Value::as_f64)
            .or(DEFAULT_FALLBACK_MIN)
            .filter(|m| m.is_finite() && *m > 0.0)
            .map(|m| Duration::from_secs_f64((m * 60.0).clamp(1.0, 24.0 * 3600.0)));
        let p = &e["phaseModels"];
        let (knowledge, summary) = match &e["knowledge"] {
            Value::Bool(b) => (*b, false),
            Value::Object(o) => (o.get("enabled").and_then(Value::as_bool).unwrap_or(true), o.get("summary").and_then(Value::as_bool).unwrap_or(false)),
            _ => (true, false),
        };
        Tuning {
            wake_debounce: debounce,
            wake_fallback: fallback,
            wake_mode: super::wake::Mode::parse(w.get("mode")),
            phase_models: PhaseModels { planning: PhaseModel::parse(p.get("planning")), running: PhaseModel::parse(p.get("running")), review: PhaseModel::parse(p.get("review")) },
            knowledge,
            knowledge_summary: summary,
            prompt_profile: super::prompt_tier::Profile::parse(&e["promptProfile"]),
        }
    }
}

/// Запись проекта из хранилища (`None` — хранилища или проекта нет).
pub fn entry(desk: &Desk, pid: &str) -> Option<Value> {
    crate::project_store::stored_project(&desk.paths.data_dir, pid)
}

pub fn get(desk: &Desk, pid: &str) -> Tuning {
    entry(desk, pid).map(|e| Tuning::from_entry(&e)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_keep_old_behaviour_and_parse_settings() {
        let d = Tuning::default();
        assert!(d.phase_models.all_auto() && d.knowledge && !d.knowledge_summary);
        let t = Tuning::from_entry(&json!({
            "curatorWake": { "debounceSeconds": 3, "fallbackMinutes": 0.5 },
            "phaseModels": { "planning": "opus", "running": "router", "review": "auto" },
            "knowledge": { "enabled": false, "summary": true }
        }));
        assert_eq!(t.wake_debounce, Some(Duration::from_secs(3)));
        assert_eq!(t.wake_fallback, Some(Duration::from_secs(30)));
        assert_eq!(t.phase_models.planning, PhaseModel::Model("opus".into()));
        assert_eq!(*t.phase_models.for_phase("running"), PhaseModel::Router);
        assert_eq!(*t.phase_models.for_phase("review"), PhaseModel::Auto);
        assert!(!t.knowledge && t.knowledge_summary);
        assert!(!Tuning::from_entry(&json!({ "knowledge": false })).knowledge);
        assert_eq!(Tuning::from_entry(&json!({ "curatorWake": { "fallbackMinutes": 0 } })).wake_fallback, None);
    }
}
