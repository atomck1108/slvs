//! Какие модели чаще берут в проекте: счётчик ходов по (проект, модель) для выбора модели.
//!
//! Каждый законченный ход сессии ([`crate::claude_api::ClaudeHost::turn_usage`]) прибавляет единицу в
//! `DATA_DIR/usage/model-usage.json` — по дням, чтобы считать последние 30 дней, плюс время последнего
//! хода. Хранится на сервере, поэтому список одинаков на ПК и телефоне и переживает переустановку.
//! `GET /api/models/usage?project=<id>` отдаёт первые модели проекта; у проекта без истории —
//! самые частые по всем проектам.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Mutex;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::util::{iso_from_millis, now_millis};

const DAY_MS: i64 = 86_400_000;
/// Окно ранжирования.
pub const WINDOW_DAYS: i64 = 30;
/// Дни старше этого выбрасываются из файла (итог `total` остаётся).
const KEEP_DAYS: i64 = 90;
const TOP: usize = 5;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counter {
    /// Ходов за всё время.
    total: u64,
    /// Время последнего хода, мс.
    last_used: i64,
    /// Номер дня (мс / сутки) → ходов за день.
    days: BTreeMap<i64, u64>,
}

impl Counter {
    fn recent(&self, now: i64) -> u64 {
        let from = now / DAY_MS - (WINDOW_DAYS - 1);
        self.days.range(from..).map(|(_, n)| n).sum()
    }
}

/// project id → model id → счётчик.
type Data = BTreeMap<String, BTreeMap<String, Counter>>;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedModel {
    pub model: String,
    /// Ходов за последние 30 дней.
    pub turns: u64,
    pub total: u64,
    pub last_used: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTop {
    /// `project` — по истории проекта, `all` — проекта нет в истории, по всем проектам.
    pub scope: &'static str,
    pub models: Vec<UsedModel>,
}

pub struct ModelUsage {
    file: PathBuf,
    data: Mutex<Data>,
}

impl ModelUsage {
    pub fn new(data_dir: &FsPath) -> ModelUsage {
        let file = data_dir.join("usage").join("model-usage.json");
        let data = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        ModelUsage { file, data: Mutex::new(data) }
    }

    /// Учесть законченный ход (без модели — не учитывается).
    pub fn record(&self, project: &str, model: Option<&str>) {
        self.record_at(project, model, now_millis());
    }

    pub fn record_at(&self, project: &str, model: Option<&str>, now: i64) {
        let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else { return };
        let mut data = self.data.lock().unwrap();
        let c = data.entry(project.to_string()).or_default().entry(model.to_string()).or_default();
        c.total += 1;
        c.last_used = c.last_used.max(now);
        *c.days.entry(now / DAY_MS).or_default() += 1;
        let oldest = now / DAY_MS - KEEP_DAYS;
        c.days.retain(|d, _| *d >= oldest);
        if let Err(e) = save(&self.file, &data) {
            tracing::warn!("{}: {e}", self.file.display());
        }
    }

    pub fn top(&self, project: &str) -> UsageTop {
        self.top_at(project, now_millis(), TOP)
    }

    pub fn top_at(&self, project: &str, now: i64, limit: usize) -> UsageTop {
        let data = self.data.lock().unwrap();
        match data.get(project).filter(|m| !m.is_empty()) {
            Some(models) => UsageTop { scope: "project", models: rank(models.iter().map(|(m, c)| (m.clone(), c.clone())), now, limit) },
            None => {
                let mut all: HashMap<String, Counter> = HashMap::new();
                for c in data.values().flat_map(|m| m.iter()) {
                    let a = all.entry(c.0.clone()).or_default();
                    a.total += c.1.total;
                    a.last_used = a.last_used.max(c.1.last_used);
                    for (d, n) in &c.1.days {
                        *a.days.entry(*d).or_default() += n;
                    }
                }
                UsageTop { scope: "all", models: rank(all.into_iter(), now, limit) }
            }
        }
    }
}

/// Больше ходов за 30 дней — выше; при равенстве — кто брался позже.
fn rank(models: impl Iterator<Item = (String, Counter)>, now: i64, limit: usize) -> Vec<UsedModel> {
    let mut list: Vec<(String, Counter, u64)> = models.map(|(m, c)| {
        let r = c.recent(now);
        (m, c, r)
    }).collect();
    list.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.last_used.cmp(&a.1.last_used)).then(a.0.cmp(&b.0)));
    list.into_iter()
        .take(limit)
        .map(|(model, c, turns)| UsedModel { model, turns, total: c.total, last_used: iso_from_millis(c.last_used) })
        .collect()
}

fn save(file: &FsPath, data: &Data) -> std::io::Result<()> {
    crate::util::write_atomic(file, serde_json::to_vec(data)?)
}

/// `GET /api/models/usage?project=<id>`.
pub async fn usage_route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let cfg = desk.config();
    let project = q.get("project").map(String::as_str).unwrap_or(cfg.default_project_id());
    let top = desk.model_usage.top(project);
    let name = crate::projects::list_projects(&desk.config(), &HashMap::new())
        .into_iter()
        .find(|p| p.id == project)
        .map(|p| p.name)
        .unwrap_or_else(|| project.to_string());
    Json(serde_json::json!({ "project": project, "projectName": name, "scope": top.scope, "models": top.models })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn names(t: &UsageTop) -> Vec<&str> {
        t.models.iter().map(|m| m.model.as_str()).collect()
    }

    #[test]
    fn ranks_by_recent_turns_then_recency_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let u = ModelUsage::new(dir.path());
        // Старые ходы (60 дней назад) не идут в окно, но остаются в total.
        for _ in 0..10 {
            u.record_at("mega", Some("opus"), NOW - 60 * DAY_MS);
        }
        u.record_at("mega", Some("cursor/gpt-5"), NOW - 2 * DAY_MS);
        u.record_at("mega", Some("cursor/gpt-5"), NOW - DAY_MS);
        u.record_at("mega", Some("bothub/qwen"), NOW - 3 * DAY_MS);
        u.record_at("mega", Some("sonnet"), NOW - 5 * DAY_MS);
        u.record_at("mega", None, NOW);
        u.record_at("other", Some("haiku"), NOW);

        let t = u.top_at("mega", NOW, 5);
        assert_eq!(t.scope, "project");
        // gpt-5: 2 хода; qwen и sonnet по одному — qwen позже; opus: 0 за окно.
        assert_eq!(names(&t), ["cursor/gpt-5", "bothub/qwen", "sonnet", "opus"]);
        assert_eq!(t.models[0].turns, 2);
        assert_eq!(t.models[3].turns, 0);
        assert_eq!(t.models[3].total, 10);
        assert_eq!(u.top_at("mega", NOW, 2).models.len(), 2);

        // Переживает перезапуск.
        let again = ModelUsage::new(dir.path());
        assert_eq!(names(&again.top_at("mega", NOW, 5)), names(&t));
        assert!(dir.path().join("usage/model-usage.json").exists());
    }

    #[test]
    fn falls_back_to_all_projects() {
        let dir = tempfile::tempdir().unwrap();
        let u = ModelUsage::new(dir.path());
        u.record_at("a", Some("opus"), NOW);
        u.record_at("b", Some("opus"), NOW - DAY_MS);
        u.record_at("b", Some("sonnet"), NOW);
        let t = u.top_at("fresh", NOW, 5);
        assert_eq!(t.scope, "all");
        assert_eq!(names(&t), ["opus", "sonnet"]);
        assert_eq!(t.models[0].turns, 2);
    }
}
