//! Вызовы скиллов по моделям: сколько раз модель сама вызвала скилл (инструмент `Skill`) и где,
//! похоже, должна была, но не вызвала. Для «Статистики» и раздела скиллов в настройках проекта.
//!
//! Вызовы и модели — из разбора транскриптов `efficiency::parse` (у вызова `Skill` подпись
//! «Skill <имя>»); тексты (первое сообщение, вердикт «ИТОГ: готово», сообщение фазы Review) — свой
//! короткий проход по тем же строкам.
//!
//! «Должна была» (оценка, не точный счёт):
//! - `verify` — перед каждым «ИТОГ: готово» со старта фазы Review (или с начала сессии) не было вызова `verify`;
//! - `bug-fix` — задача-баг (`skill_inject::is_bug_task` / `is_bug_text`), а вызова нет за всю сессию;
//! - прочие скиллы — в задаче не меньше двух ключевых слов из описания скилла (слова, общие для
//!   четверти скиллов и больше, не считаются), а вызова нет.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Path as AxPath, Query, State};
use axum::response::{IntoResponse, Response as HttpResponse};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

use super::efficiency::{self, Sess};
use super::skill_inject::{self, SkillMeta};
use super::store::Task;

/// Сессия (транскрипт) с точки зрения скиллов.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionUse {
    /// Модель большинства ответов.
    pub model: String,
    pub responses: u64,
    /// Скиллы, которые модель вызвала сама (по порядку).
    pub skills: Vec<String>,
    /// Скиллы, вызванные владельцем командой (`/verify`).
    pub owner: Vec<String>,
    /// Первое сообщение сессии (задача или сообщение фазы).
    pub first_text: String,
    pub cwd: Option<String>,
    /// Вердиктов «ИТОГ: готово».
    pub claims: u32,
    /// Из них без вызова `verify` со старта Review.
    pub claims_unverified: u32,
}

/// Имя скилла из вызова (`plugin:skill` → `skill`).
fn skill_name(label: &str) -> Option<String> {
    let n = label.strip_prefix("Skill ")?.trim();
    let n = n.trim_start_matches('/');
    let n = n.rsplit(':').next().unwrap_or(n);
    (!n.is_empty()).then(|| n.to_string())
}

fn user_text(r: &Value) -> Option<String> {
    if r["isMeta"].as_bool() == Some(true) || r["isCompactSummary"].as_bool() == Some(true) {
        return None;
    }
    match &r["message"]["content"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let t: Vec<&str> = a.iter().filter(|b| b["type"].as_str() == Some("text")).filter_map(|b| b["text"].as_str()).collect();
            (!t.is_empty()).then(|| t.join("\n"))
        }
        _ => None,
    }
}

fn is_review_start(text: &str) -> bool {
    // «Фаза Review» — сообщения старых версий (промпты фаз были по-русски).
    let head = text.trim_start();
    let head = head.strip_prefix(crate::claude_api::PANEL_MARK).unwrap_or(head).trim_start();
    ["Phase Review", "Фаза Review"].iter().any(|p| head.starts_with(p) || text.contains(&format!("\n{p}")))
}

/// Разбор транскрипта (только строки не раньше `since`, ISO UTC; пусто — все).
pub fn parse(text: &str, since: &str) -> SessionUse {
    let rs = efficiency::parse(text);
    let rs: Vec<&efficiency::Response> = rs.iter().filter(|r| since.is_empty() || r.ts.as_str() >= since).collect();
    let mut u = SessionUse::default();
    let mut models: HashMap<&str, u64> = HashMap::new();
    // (время, имя) вызовов скиллов моделью.
    let mut calls: Vec<(&str, String)> = Vec::new();
    for r in &rs {
        if !r.model.is_empty() {
            *models.entry(r.model.as_str()).or_default() += 1;
        }
        for c in r.calls.iter().filter(|c| c.name == "Skill") {
            if let Some(n) = skill_name(&c.label) {
                u.skills.push(n.clone());
                calls.push((r.ts.as_str(), n));
            }
        }
    }
    u.responses = rs.len() as u64;
    u.model = models.into_iter().max_by_key(|(m, n)| (*n, m.to_string())).map(|(m, _)| m.to_string()).unwrap_or_default();
    // Тексты: первое сообщение, команды владельца, начало Review, вердикты.
    let skip_side = text.contains("\"isSidechain\":false");
    let mut review_from = String::new();
    for line in text.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line.trim()) else { continue };
        if skip_side && r["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        let ts = r["timestamp"].as_str().unwrap_or("");
        if !since.is_empty() && !ts.is_empty() && ts < since {
            continue;
        }
        if u.cwd.is_none() {
            u.cwd = r["cwd"].as_str().map(str::to_string);
        }
        match r["type"].as_str() {
            Some("user") => {
                let Some(t) = user_text(&r) else { continue };
                if let Some(cmd) = t.split("<command-name>").nth(1).and_then(|x| x.split("</command-name>").next()) {
                    let n = cmd.trim().trim_start_matches('/');
                    u.owner.push(n.rsplit(':').next().unwrap_or(n).to_string());
                    continue;
                }
                if u.first_text.is_empty() && !t.trim().is_empty() && !t.contains("<local-command") {
                    u.first_text = t.chars().take(4000).collect();
                }
                if is_review_start(&t) {
                    review_from = ts.to_string();
                }
            }
            Some("assistant") => {
                let texts: Vec<&str> = r["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"].as_str() == Some("text")).filter_map(|b| b["text"].as_str()).collect();
                if texts.is_empty() || super::prompts::review_verdict(&texts.join("\n")) != Some(Ok(())) {
                    continue;
                }
                u.claims += 1;
                let verified = calls.iter().any(|(cts, n)| n == "verify" && *cts >= review_from.as_str() && (ts.is_empty() || *cts <= ts));
                if !verified {
                    u.claims_unverified += 1;
                }
            }
            _ => {}
        }
    }
    u
}

// ---------- ожидания ----------

/// Что известно о задаче сессии и скиллах проекта.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    pub bug: bool,
    pub task_text: String,
    /// Какие скиллы есть.
    pub available: HashSet<String>,
    /// Ключевые слова прочих скиллов (без `verify` и `bug-fix`).
    pub keywords: Vec<(String, Vec<String>)>,
}

const STOP: &[&str] = &[
    "about", "after", "before", "being", "which", "their", "there", "these", "those", "other", "should", "would", "could", "every", "works", "working", "using", "change", "changes",
    "asks", "users", "project", "including", "common", "when", "without", "where", "while", "proje", "когда", "чтобы", "после", "перед", "через", "только", "можно", "нужно", "задачи",
    "проект", "которы", "своего", "своей", "также", "через",
];

fn stems(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.to_lowercase().split(|c: char| !c.is_alphabetic()) {
        if w.chars().count() < 5 {
            continue;
        }
        let s: String = w.chars().take(6).collect();
        if !STOP.iter().any(|x| s.starts_with(&x.chars().take(6).collect::<String>())) && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Ключевые слова скиллов по описаниям; слова, общие для четверти скиллов и больше (при 4+), выкидываются.
pub fn keyword_sets(skills: &[SkillMeta]) -> Vec<(String, Vec<String>)> {
    let special = |n: &str| matches!(n, "verify" | "bug-fix" | "bugfix" | "fix-bug");
    let sets: Vec<(String, Vec<String>)> = skills.iter().filter(|s| !special(&s.name)).map(|s| (s.name.clone(), stems(&format!("{} {}", s.name.replace('-', " "), s.description)))).collect();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for (_, ks) in &sets {
        for k in ks {
            *df.entry(k.as_str()).or_default() += 1;
        }
    }
    let limit = if sets.len() >= 4 { sets.len() / 4 } else { usize::MAX };
    sets.iter().map(|(n, ks)| (n.clone(), ks.iter().filter(|k| df.get(k.as_str()).copied().unwrap_or(0) <= limit.max(1)).cloned().collect())).collect()
}

impl Ctx {
    pub fn new(skills: &[SkillMeta], task_text: &str, bug: bool) -> Ctx {
        Ctx { bug, task_text: task_text.to_string(), available: skills.iter().map(|s| s.name.clone()).collect(), keywords: keyword_sets(skills) }
    }
    /// Прочие скиллы, подходящие задаче по ключевым словам (не меньше двух).
    pub fn matching(&self) -> Vec<&str> {
        let words: Vec<String> = stems(&self.task_text);
        self.keywords.iter().filter(|(_, ks)| ks.iter().filter(|k| words.contains(k)).count() >= 2).map(|(n, _)| n.as_str()).collect()
    }
}

/// Сводка по модели.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUse {
    pub sessions: u64,
    pub responses: u64,
    pub skill_calls: u64,
    pub owner_calls: u64,
    /// Сессий, где модель хоть раз вызвала скилл.
    pub sessions_with_skill: u64,
    pub calls_per_task: f64,
    pub top: BTreeMap<String, u64>,
    pub verify_expected: u64,
    pub verify_missed: u64,
    pub bug_tasks: u64,
    pub bug_missed: u64,
    pub keyword_expected: u64,
    pub keyword_missed: u64,
    /// Всего пропусков (оценка).
    pub missed: u64,
}

impl ModelUse {
    pub fn add_session(&mut self, u: &SessionUse, ctx: &Ctx) {
        self.sessions += 1;
        self.responses += u.responses;
        self.skill_calls += u.skills.len() as u64;
        self.owner_calls += u.owner.iter().filter(|n| ctx.available.contains(*n)).count() as u64;
        self.sessions_with_skill += u64::from(!u.skills.is_empty());
        for s in &u.skills {
            *self.top.entry(s.clone()).or_default() += 1;
        }
        let used = |n: &str| u.skills.iter().chain(&u.owner).any(|s| s == n);
        if ctx.available.contains("verify") {
            self.verify_expected += u64::from(u.claims);
            self.verify_missed += u64::from(u.claims_unverified);
        }
        if ctx.bug {
            if let Some(b) = ["bug-fix", "bugfix", "fix-bug"].into_iter().find(|b| ctx.available.contains(*b)) {
                self.bug_tasks += 1;
                self.bug_missed += u64::from(!used(b));
            }
        }
        for n in ctx.matching() {
            self.keyword_expected += 1;
            self.keyword_missed += u64::from(!used(n));
        }
        self.finish();
    }
    pub fn merge(&mut self, o: &ModelUse) {
        self.sessions += o.sessions;
        self.responses += o.responses;
        self.skill_calls += o.skill_calls;
        self.owner_calls += o.owner_calls;
        self.sessions_with_skill += o.sessions_with_skill;
        for (k, v) in &o.top {
            *self.top.entry(k.clone()).or_default() += v;
        }
        self.verify_expected += o.verify_expected;
        self.verify_missed += o.verify_missed;
        self.bug_tasks += o.bug_tasks;
        self.bug_missed += o.bug_missed;
        self.keyword_expected += o.keyword_expected;
        self.keyword_missed += o.keyword_missed;
        self.finish();
    }
    fn finish(&mut self) {
        self.missed = self.verify_missed + self.bug_missed + self.keyword_missed;
        self.calls_per_task = if self.sessions == 0 { 0.0 } else { self.skill_calls as f64 / self.sessions as f64 };
    }
}

/// Сводка: по моделям и по провайдерам (семейство или маршрут).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Usage {
    pub total: ModelUse,
    pub models: BTreeMap<String, ModelUse>,
}

impl Usage {
    pub fn add(&mut self, u: &SessionUse, ctx: &Ctx) {
        if u.responses == 0 {
            return;
        }
        let key = if u.model.is_empty() { "?".to_string() } else { u.model.clone() };
        let mut one = ModelUse::default();
        one.add_session(u, ctx);
        self.models.entry(key).or_default().merge(&one);
        self.total.merge(&one);
    }
    pub fn providers(&self) -> BTreeMap<String, ModelUse> {
        let mut out: BTreeMap<String, ModelUse> = BTreeMap::new();
        for (m, s) in &self.models {
            out.entry(crate::models::provider_of(m, None, None).to_string()).or_default().merge(s);
        }
        out
    }
    pub fn to_json(&self) -> Value {
        let rows = |m: &BTreeMap<String, ModelUse>, key: &str| -> Vec<Value> {
            let mut v: Vec<Value> = m
                .iter()
                .map(|(k, s)| {
                    let mut x = serde_json::to_value(s).unwrap_or_default();
                    x[key] = json!(k);
                    x["claude"] = json!(skill_inject::is_claude(Some(k)) || k == "claude");
                    x
                })
                .collect();
            v.sort_by_key(|x| std::cmp::Reverse(x["sessions"].as_u64().unwrap_or(0)));
            v
        };
        json!({ "total": self.total, "models": rows(&self.models, "model"), "providers": rows(&self.providers(), "provider") })
    }
}

// ---------- сессии проекта ----------

pub fn since_iso(days: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days)).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Сессии проекта: задачи (с задачей) и куратор.
pub fn project_sessions(desk: &Desk, pid: &str) -> Vec<(Sess, Option<Task>)> {
    let board = desk.board.get(pid);
    let mut out: Vec<(Sess, Option<Task>)> = Vec::new();
    for t in &board.tasks {
        for s in efficiency::task_sessions(desk, pid, t) {
            out.push((s, Some(t.clone())));
        }
    }
    let croute = board.curator.model.as_deref().and_then(crate::models::route_of).map(str::to_string);
    for sdk in board.curator.sdk_session_id.iter().chain(&board.curator.retired) {
        out.push(((sdk.clone(), desk.claude().find_stored_session(sdk).and_then(|s| s.cwd), croute.clone()), None));
    }
    let mut seen = HashSet::new();
    out.retain(|(s, _)| seen.insert(s.0.clone()));
    out
}

fn read(sess: &Sess, since: &str) -> Option<SessionUse> {
    let path = desk_claude::history::find_transcript(&desk_claude::history::claude_config_dir(), &sess.0, sess.1.as_deref())?;
    let mut u = parse(&std::fs::read_to_string(path).ok()?, since);
    if let Some(route) = &sess.2 {
        if !u.model.is_empty() && !u.model.contains('/') {
            u.model = format!("{route}/{}", u.model);
        }
    }
    Some(u)
}

/// Сводка по сессиям проекта.
pub fn analyze_project(sessions: &[(Sess, Option<Task>)], skills: &[SkillMeta], since: &str) -> Usage {
    let mut usage = Usage::default();
    for (s, t) in sessions {
        let Some(u) = read(s, since) else { continue };
        let ctx = match t {
            Some(t) => Ctx::new(skills, &format!("{}\n{}", t.title, t.description), skill_inject::is_bug_task(t)),
            None => Ctx { available: skills.iter().map(|s| s.name.clone()).collect(), ..Default::default() },
        };
        usage.add(&u, &ctx);
    }
    usage
}

/// Вызовы каждого скилла по моделям (для раздела скиллов в настройках).
pub fn per_skill(sessions: &[(Sess, Option<Task>)], since: &str, names: &[String]) -> HashMap<String, BTreeMap<String, u64>> {
    let mut out: HashMap<String, BTreeMap<String, u64>> = HashMap::new();
    for (s, _) in sessions {
        let Some(u) = read(s, since) else { continue };
        for n in u.skills.iter().filter(|n| names.contains(n)) {
            *out.entry(n.clone()).or_default().entry(if u.model.is_empty() { "?".into() } else { u.model.clone() }).or_default() += 1;
        }
    }
    out
}

/// `GET /api/p/:pid/board/skills/usage?days=7`.
async fn usage_route(State(desk): State<AppState>, AxPath(pid): AxPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<HttpResponse, ApiError> {
    if !super::native(&desk.config(), &pid) {
        return Err(super::no_board(&desk.config()));
    }
    let days: i64 = q.get("days").and_then(|d| d.parse().ok()).unwrap_or(7);
    let sessions = project_sessions(&desk, &pid);
    let skills = skill_inject::discover(&desk, &pid);
    let entry = super::tuning::entry(&desk, &pid).unwrap_or(Value::Null);
    let essential: Vec<String> = skills.iter().filter(|s| skill_inject::conf(s, &entry).essential).map(|s| s.name.clone()).collect();
    let mode = skill_inject::Mode::parse(&entry[skill_inject::MODE_KEY]).as_str();
    let n_skills = skills.len();
    let usage = tokio::task::spawn_blocking(move || analyze_project(&sessions, &skills, &since_iso(days)))
        .await
        .map_err(|e| ApiError::new(500, format!("{e}")))?;
    let mut v = usage.to_json();
    v["days"] = json!(days);
    v["skills"] = json!(n_skills);
    v["essential"] = json!(essential);
    v["mode"] = json!(mode);
    Ok(Json(v).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/skills/usage", get(usage_route))
}
