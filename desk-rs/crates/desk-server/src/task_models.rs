//! Модели агентов доски: модель доски по умолчанию, своя модель у задачи, решение маршрутизатора
//! для «Авто» и запасная модель на время остановки Claude на 95 %. Хранятся в
//! `DATA_DIR/agtx-models.json` (имя файла — со времён доски agtx).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::claude_stop::is_claude_subscription;
use crate::model_router::Decision;
use crate::types::{AgtxTask, BoardModels, BoardState};

/// Настройки моделей: `DATA_DIR/agtx-models.json`.
const STORE_FILE: &str = "agtx-models.json";

/// Модели доски одного проекта.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectModels {
    /// Модель агентов по умолчанию; `None` — как у Claude Code (Claude).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Модель на время остановки Claude; `None` — `limits.claude.agtxFallbackModel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// Своя модель задачи: id задачи → модель (`auto` — выбирает маршрутизатор).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tasks: BTreeMap<String, String>,
    /// Решения маршрутизатора по задачам (`model_router.rs`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routed: BTreeMap<String, Decision>,
}

/// Выбор «Авто»: модель задачи выбирает маршрутизатор.
pub const AUTO: &str = "auto";
/// Выбор «Claude Code по умолчанию»: без `--model`.
pub const DEFAULT: &str = "default";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectModels>,
}

/// Откуда модель агента.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Task,
    Project,
    Router,
    Fallback,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Task => "task",
            Source::Project => "project",
            Source::Router => "router",
            Source::Fallback => "fallback",
        }
    }
}

/// Модель, с которой агент запустится; `model: None` — модель Claude Code по умолчанию.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub model: Option<String>,
    pub source: Option<Source>,
}

fn clean(m: Option<&str>) -> Option<String> {
    m.map(str::trim).filter(|m| !m.is_empty()).map(String::from)
}

/// Что выбрано для задачи: своя модель, иначе доски, иначе «Авто» (если маршрутизатор включён),
/// иначе Claude Code по умолчанию. `(выбор, источник)`; выбор `None` — по умолчанию.
pub fn choice(p: &ProjectModels, task: Option<&str>, router_on: bool) -> (Option<String>, Option<Source>) {
    if let Some(m) = task.and_then(|t| p.tasks.get(t)).and_then(|m| clean(Some(m))) {
        return (Some(m), Some(Source::Task));
    }
    if let Some(m) = clean(p.default.as_deref()) {
        return (Some(m), Some(Source::Project));
    }
    if router_on {
        return (Some(AUTO.into()), Some(Source::Project));
    }
    (None, None)
}

/// Модель агента: своя у задачи, иначе доски; «Авто» — решение маршрутизатора (без решения — по
/// умолчанию). Пока Claude остановлен, модель Claude (и модель по умолчанию) заменяется запасной —
/// проекта или общей; без запасной остаётся как есть (агент ждёт).
pub fn resolve(p: &ProjectModels, task: Option<&str>, stopped: bool, global_fallback: Option<&str>, router_on: bool) -> Resolved {
    let (picked, source) = choice(p, task, router_on);
    let (model, source) = match picked.as_deref() {
        Some(AUTO) => match task.and_then(|t| p.routed.get(t)).and_then(|d| d.model.clone()) {
            Some(m) => (Some(m), Some(Source::Router)),
            None => (None, None),
        },
        Some(DEFAULT) => (None, source),
        _ => (picked, source),
    };
    if stopped && is_claude_subscription(model.as_deref()) {
        if let Some(f) = clean(p.fallback.as_deref()).or_else(|| clean(global_fallback)) {
            return Resolved { model: Some(f), source: Some(Source::Fallback) };
        }
    }
    Resolved { model, source }
}

pub struct TaskModels {
    data_dir: PathBuf,
    store: Mutex<Store>,
    /// `limits.claude.agtxFallbackModel`.
    pub global_fallback: Option<String>,
    /// Маршрутизатор включён: «Авто» — выбор по умолчанию.
    pub router_on: bool,
}

impl TaskModels {
    pub fn load(data_dir: &Path, global_fallback: Option<String>, router_on: bool) -> Arc<TaskModels> {
        let store = std::fs::read_to_string(data_dir.join(STORE_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Arc::new(TaskModels { data_dir: data_dir.to_path_buf(), store: Mutex::new(store), global_fallback, router_on })
    }

    pub fn project(&self, project_id: &str) -> ProjectModels {
        self.store.lock().unwrap().projects.get(project_id).cloned().unwrap_or_default()
    }

    fn save(&self, store: &Store) -> anyhow::Result<()> {
        crate::util::write_json_pretty(&self.data_dir.join(STORE_FILE), store)
    }

    pub fn update(&self, project_id: &str, f: impl FnOnce(&mut ProjectModels)) -> anyhow::Result<ProjectModels> {
        let mut store = self.store.lock().unwrap();
        let mut p = store.projects.get(project_id).cloned().unwrap_or_default();
        f(&mut p);
        if p == ProjectModels::default() {
            store.projects.remove(project_id);
        } else {
            store.projects.insert(project_id.to_string(), p.clone());
        }
        self.save(&store)?;
        Ok(p)
    }

    /// Настройки доски: `Some("")` — сбросить, `None` — не трогать.
    pub fn set_project(&self, project_id: &str, default: Option<&str>, fallback: Option<&str>) -> anyhow::Result<ProjectModels> {
        self.update(project_id, |p| {
            if let Some(d) = default {
                p.default = clean(Some(d));
            }
            if let Some(f) = fallback {
                p.fallback = clean(Some(f));
            }
        })
    }

    /// Своя модель задачи; пустая — как у доски.
    pub fn set_task(&self, project_id: &str, task_id: &str, model: Option<&str>) -> anyhow::Result<ProjectModels> {
        if task_id.is_empty() || !task_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            anyhow::bail!("Некорректный id задачи: {task_id}");
        }
        self.update(project_id, |p| match clean(model) {
            Some(m) => {
                p.tasks.insert(task_id.to_string(), m);
            }
            None => {
                p.tasks.remove(task_id);
            }
        })
    }

    /// Убрать модели задач, которых на доске больше нет.
    pub fn prune(&self, project_id: &str, alive: &[String]) {
        let stale = {
            let store = self.store.lock().unwrap();
            store.projects.get(project_id).is_some_and(|p| p.tasks.keys().chain(p.routed.keys()).any(|t| !alive.contains(t)))
        };
        if stale {
            let _ = self.update(project_id, |p| {
                p.tasks.retain(|t, _| alive.contains(t));
                p.routed.retain(|t, _| alive.contains(t));
            });
        }
    }

    /// Доска с моделями: настройки доски и у каждой задачи — модель следующего запуска.
    pub fn annotate(&self, project_id: &str, board: &mut BoardState, stopped: bool) {
        let p = self.project(project_id);
        let global = self.global_fallback.as_deref();
        for t in &mut board.tasks {
            annotate_task(&p, t, stopped, global, self.router_on);
        }
        board.models = Some(BoardModels {
            default_model: p.default.clone(),
            fallback_model: p.fallback.clone(),
            global_fallback_model: self.global_fallback.clone(),
            claude_stopped: stopped,
            effective_default: resolve(&p, None, stopped, global, self.router_on).model,
            router_on: self.router_on,
            effort: None,
        });
    }
}

pub fn annotate_task(p: &ProjectModels, t: &mut AgtxTask, stopped: bool, global: Option<&str>, router_on: bool) {
    let r = resolve(p, Some(&t.id), stopped, global, router_on);
    t.model_choice = choice(p, Some(&t.id), router_on).0;
    t.route = p.routed.get(&t.id).cloned();
    t.model = r.model;
    t.model_source = r.source.map(|s| s.as_str().to_string());
    t.model_override = p.tasks.get(&t.id).cloned();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pm(default: Option<&str>, fallback: Option<&str>, tasks: &[(&str, &str)]) -> ProjectModels {
        ProjectModels {
            default: default.map(String::from),
            fallback: fallback.map(String::from),
            tasks: tasks.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            routed: BTreeMap::new(),
        }
    }

    #[test]
    fn task_overrides_project_default() {
        let p = pm(Some("gpt-5"), None, &[("t1", "gemini-2.5-pro")]);
        assert_eq!(resolve(&p, Some("t1"), false, None, false), Resolved { model: Some("gemini-2.5-pro".into()), source: Some(Source::Task) });
        assert_eq!(resolve(&p, Some("t2"), false, None, false), Resolved { model: Some("gpt-5".into()), source: Some(Source::Project) });
        assert_eq!(resolve(&ProjectModels::default(), Some("t2"), false, None, false), Resolved { model: None, source: None });
    }

    #[test]
    fn fallback_only_replaces_claude_while_stopped() {
        let p = pm(None, None, &[("gpt", "gpt-5"), ("son", "sonnet")]);
        // Claude работает — запасная не нужна.
        assert_eq!(resolve(&p, Some("x"), false, Some("gpt-5"), false).model, None);
        // Остановлен: модель по умолчанию и sonnet → общая запасная; GPT остаётся GPT.
        assert_eq!(resolve(&p, Some("x"), true, Some("gpt-5"), false), Resolved { model: Some("gpt-5".into()), source: Some(Source::Fallback) });
        assert_eq!(resolve(&p, Some("son"), true, Some("gpt-5"), false).source, Some(Source::Fallback));
        assert_eq!(resolve(&p, Some("gpt"), true, Some("gemini-2.5-pro"), false), Resolved { model: Some("gpt-5".into()), source: Some(Source::Task) });
        // Запасная проекта важнее общей; без запасной — как было (агент ждёт сброса).
        let own = pm(Some("opus"), Some("cursor/gpt-5"), &[]);
        assert_eq!(resolve(&own, None, true, Some("gpt-5"), false).model.as_deref(), Some("cursor/gpt-5"));
        assert_eq!(resolve(&own, None, true, None, false).model.as_deref(), Some("cursor/gpt-5"));
        assert_eq!(resolve(&pm(Some("opus"), None, &[]), None, true, None, false), Resolved { model: Some("opus".into()), source: Some(Source::Project) });
        // bothub/claude-* идёт через BotHub, а не через подписку Claude.
        assert_eq!(resolve(&pm(Some("bothub/claude-sonnet-4"), None, &[]), None, true, Some("gpt-5"), false).source, Some(Source::Project));
    }

    #[test]
    fn auto_uses_router_decision() {
        let mut p = pm(None, None, &[("own", "gpt-5"), ("cl", "default")]);
        let d = |m: Option<&str>| Decision { model: m.map(String::from), ..Decision::default() };
        p.routed.insert("r1".into(), d(Some("gemini-2.5-pro")));
        p.routed.insert("r2".into(), d(None));
        // Маршрутизатор включён: без своей модели — «Авто», решение берётся у задачи.
        assert_eq!(choice(&p, Some("r1"), true).0.as_deref(), Some(AUTO));
        assert_eq!(resolve(&p, Some("r1"), false, None, true), Resolved { model: Some("gemini-2.5-pro".into()), source: Some(Source::Router) });
        // Решения нет или маршрутизатор не выбрал — по умолчанию; под остановкой — запасная.
        assert_eq!(resolve(&p, Some("r2"), false, None, true).model, None);
        assert_eq!(resolve(&p, Some("new"), true, Some("gpt-5"), true).source, Some(Source::Fallback));
        // Своя модель и «Claude Code по умолчанию» важнее «Авто».
        assert_eq!(resolve(&p, Some("own"), false, None, true).model.as_deref(), Some("gpt-5"));
        assert_eq!(resolve(&p, Some("cl"), false, None, true), Resolved { model: None, source: Some(Source::Task) });
        // Маршрутизатор выключен: решения не действуют.
        assert_eq!(resolve(&p, Some("r1"), false, None, false).model, None);
    }

    #[test]
    fn store_persists_and_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        let m = TaskModels::load(tmp.path(), None, false);
        m.set_project("mega", Some("gpt-5"), Some("")).unwrap();
        m.set_task("mega", "t1", Some("gemini-2.5-pro")).unwrap();
        m.set_task("mega", "t2", Some("sonnet")).unwrap();
        assert!(m.set_task("mega", "../x", Some("a")).is_err());
        let again = TaskModels::load(tmp.path(), Some("gpt-5".into()), false);
        assert_eq!(again.project("mega"), pm(Some("gpt-5"), None, &[("t1", "gemini-2.5-pro"), ("t2", "sonnet")]));
        again.prune("mega", &["t2".to_string()]);
        again.set_task("mega", "t2", Some("")).unwrap();
        again.set_project("mega", Some(""), None).unwrap();
        // Пустые настройки проекта не хранятся.
        let text = std::fs::read_to_string(tmp.path().join(STORE_FILE)).unwrap();
        assert!(!text.contains("mega"), "{text}");
    }
}
