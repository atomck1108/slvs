//! Возвраты задач — в уроки, и точность независимого ревью.
//!
//! **Уроки из возвратов.** Задачу вернули (проверки, независимое ревью, самопроверка «не готово»,
//! конфликт слияния) — возврат запоминается до слияния, а агенту в сообщении о возврате — просьба
//! передать урок в `report(lessons)`. Передал — урок встаёт в «Знания проекта» с источником
//! («#12 · проверка не прошла»). Не передал, а задачу влили — урок пишет панель: дешёвая модель
//! маршрутизатора (причина возврата и что поменялось, до [`LESSON_TOKENS`] токенов ответа) или, без неё,
//! детерминированно из названия проверки и строки ошибки. Повторы поднимают вес урока (`brief.rs`).
//!
//! **Точность ревью.** Каждое состоявшееся независимое ревью — запись: прошло или отклонено, модель,
//! замечания, коммит ветки. Отказ разбирается, когда ясно, что было дальше (следующее ревью или
//! слияние): агент поменял файлы из замечаний (или, если файлов в замечаниях нет, вообще что-то
//! поменял своими коммитами) — **по делу**; правок нет или они мимо (спорил, владелец или куратор
//! влили поверх) — **ложная тревога**. Пропуски: ревью пропустило, а проверка упала позже, или
//! владелец потом откатил слияние (`git revert` коммита слияния в базе). Сводка — по моделям и по
//! проекту («Статистика» доски) и рядом с режимом ревью в «Проверка перед слиянием».
//!
//! Хранится у проекта: `DATA_DIR/projects/<проект>/qa.json`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::{ApiError, AppState};
use crate::util::now_millis;
use crate::Desk;

use super::metrics::{DAY_MS, RET_CHECK, RET_MERGE, RET_REVIEW, RET_SELF_REVIEW};
use super::quality::ReviewResult;
use super::store::{self, Task};
use super::{gitops, ProjectCtx};

/// Потолок ответа дешёвой модели на урок.
pub const LESSON_TOKENS: u64 = 120;
/// Сколько записей ревью хранить.
const REVIEWS_CAP: usize = 1000;
/// Сколько ревью нужно, чтобы советовать режим.
pub const ENOUGH_REVIEWS: u64 = 10;

pub const OUT_PASS: &str = "pass";
pub const OUT_PENDING: &str = "pending";
pub const OUT_VALID: &str = "valid";
pub const OUT_FALSE: &str = "falseAlarm";
pub const MISS_CHECK: &str = "check";
pub const MISS_REVERT: &str = "revert";

/// Возврат задачи, который ещё не стал уроком.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingReturn {
    pub t: i64,
    /// [`RET_CHECK`], [`RET_REVIEW`], [`RET_SELF_REVIEW`], [`RET_MERGE`].
    pub kind: String,
    pub why: String,
    /// Строка ошибки проверки, замечание ревью, файлы конфликта.
    pub detail: String,
    /// Коммит ветки задачи в момент возврата: что поменялось потом — исправление.
    pub head: Option<String>,
    /// Агент уже передал урок после этого возврата.
    pub lesson: bool,
}

/// Состоявшееся независимое ревью.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewRec {
    pub t: i64,
    pub task: String,
    pub number: u64,
    pub model: String,
    /// [`OUT_PASS`], [`OUT_PENDING`] (отказ, исход неясен), [`OUT_VALID`], [`OUT_FALSE`].
    pub outcome: String,
    pub problems: Vec<String>,
    pub severity: String,
    pub repo: String,
    pub base: String,
    pub branch: String,
    /// Коммит ветки задачи, который смотрел ревьюер.
    pub head: Option<String>,
    /// Почему так решено (для страницы и отладки).
    pub note: String,
    /// Пропуск у прошедшего ревью: [`MISS_CHECK`] или [`MISS_REVERT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<String>,
    /// Коммит слияния задачи в базе (для поиска отката).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QaFile {
    pub pending: BTreeMap<String, Vec<PendingReturn>>,
    pub reviews: Vec<ReviewRec>,
    /// Когда последний раз искали откаты (мс).
    pub revert_scan: i64,
}

fn path(desk: &Desk, pid: &str) -> PathBuf {
    desk.board.knowledge_dir(pid).join("qa.json")
}

pub fn load(desk: &Desk, pid: &str) -> QaFile {
    std::fs::read_to_string(path(desk, pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

fn update<R>(desk: &Desk, pid: &str, f: impl FnOnce(&mut QaFile) -> R) -> R {
    let _g = lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut q = load(desk, pid);
    let r = f(&mut q);
    let n = q.reviews.len();
    if n > REVIEWS_CAP {
        q.reviews.drain(..n - REVIEWS_CAP);
    }
    let p = path(desk, pid);
    if let Err(e) = crate::util::write_json_pretty(&p, &q) {
        tracing::warn!("qa {pid}: {e}");
    }
    r
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        RET_CHECK => "проверка не прошла",
        RET_REVIEW => "независимое ревью отклонило",
        RET_SELF_REVIEW => "самопроверка «не готово»",
        RET_MERGE => "конфликт слияния",
        _ => "возврат",
    }
}

/// Вид возврата из `quality::send_back` (`auto` — самопроверка агента).
pub fn kind_of(send_back_kind: &str) -> &'static str {
    match send_back_kind {
        "check" => RET_CHECK,
        "review" => RET_REVIEW,
        "merge" | "conflict" => RET_MERGE,
        _ => RET_SELF_REVIEW,
    }
}

async fn rev(repo: &str, what: &str) -> Option<String> {
    gitops::git(Path::new(repo), &["rev-parse", "--verify", "-q", &format!("{what}^{{commit}}")]).await.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Строка ошибки из хвоста вывода: первая с `error`/`FAILED`/`panicked`/`ошибк`, иначе последняя непустая.
pub fn error_line(tail: &str) -> String {
    let lines: Vec<&str> = tail.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('[')).collect();
    let hit = lines.iter().find(|l| {
        let low = l.to_lowercase();
        ["error", "failed", "panicked", "ошибк", "assert", "не найден"].iter().any(|w| low.contains(w))
    });
    store::clip(hit.or(lines.last()).copied().unwrap_or(""), 200)
}

// ---------- возвраты → уроки ----------

/// Задачу вернули: запомнить до слияния. Возвращает добавку к сообщению агенту (просьба об уроке).
pub async fn on_return(desk: &Desk, pid: &str, id: &str, kind: &str, why: &str) -> String {
    let Ok(t) = desk.board.task(pid, id) else { return String::new() };
    let q = t.quality.clone().unwrap_or_default();
    let detail = match kind {
        RET_CHECK => q.checks.iter().find(|c| !c.ok && !c.skipped).map(|c| format!("«{}»: {}", c.name, error_line(&c.tail))).unwrap_or_default(),
        RET_REVIEW => q.review.as_ref().and_then(|r| r.problems.first().cloned()).map(|p| store::clip(&p, 200)).unwrap_or_default(),
        _ => String::new(),
    };
    let head = match (&t.repo, &t.branch) {
        (Some(r), Some(b)) => rev(r, b).await,
        _ => None,
    };
    let kind = kind.to_string();
    update(desk, pid, |f| {
        // Ревью пропустило, а проверка упала позже — пропуск ревью.
        if kind == RET_CHECK {
            if let Some(r) = f.reviews.iter_mut().rev().find(|r| r.task == id && r.outcome == OUT_PASS && r.miss.is_none()) {
                r.miss = Some(MISS_CHECK.into());
                r.note = format!("ревью пропустило, потом упала проверка: {}", store::clip(why, 200));
            }
        }
        let list = f.pending.entry(id.to_string()).or_default();
        list.push(PendingReturn { t: now_millis(), kind, why: store::clip(why, 300), detail, head, lesson: false });
        let n = list.len();
        if n > 10 {
            list.drain(..n - 10);
        }
    });
    if !super::tuning::get(desk, pid).knowledge {
        return String::new();
    }
    "\n\nКогда исправишь — в итоговом report передай lessons: один короткий урок об этом возврате (что пошло не так и как не повторить), если он сбережёт время следующим агентам.".into()
}

/// Источник урока: «#12 · проверка не прошла».
fn source(t: Option<&Task>, kind: &str) -> String {
    match t {
        Some(t) if t.number > 0 => format!("#{} · {}", t.number, kind_label(kind)),
        _ => kind_label(kind).to_string(),
    }
}

/// Отчёт агента с уроками: после возврата — с источником (возврат отмечается как разобранный).
pub async fn on_report(desk: &Desk, pid: &str, task: &str, lessons: &[String]) -> usize {
    if lessons.is_empty() {
        return 0;
    }
    let kind = update(desk, pid, |f| {
        let list = f.pending.get_mut(task)?;
        let open: Vec<&mut PendingReturn> = list.iter_mut().filter(|p| !p.lesson).collect();
        let kind = open.last().map(|p| p.kind.clone());
        for p in open {
            p.lesson = true;
        }
        kind
    });
    let t = desk.board.task(pid, task).ok();
    let src = kind.map(|k| source(t.as_ref(), &k));
    super::brief::add_lessons_from(desk, pid, Some(task), src.as_deref(), lessons).await
}

/// Что агент поменял своими коммитами (без слияний базы) от `from` до `to`: (коммитов, файлы).
pub async fn agent_changes(repo: &Path, from: &str, to: &str) -> (usize, Vec<String>) {
    let range = format!("{from}..{to}");
    let commits = gitops::git(repo, &["rev-list", "--no-merges", "--count", &range]).await.ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let files: BTreeSet<String> = gitops::git(repo, &["log", "--no-merges", "--name-only", "--format=", &range]).await.unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    (commits, files.into_iter().collect())
}

/// Урок без агента: строго из вида возврата, причины и того, что поменялось.
pub fn fallback_lesson(p: &PendingReturn, files: &[String]) -> String {
    let fixed = match files.len() {
        0 => String::new(),
        1..=3 => format!(" Исправлено в {}.", files.join(", ")),
        n => format!(" Исправлено в {n} файлах ({}, …).", files[..2].join(", ")),
    };
    let what = match p.kind.as_str() {
        RET_CHECK if !p.detail.is_empty() => format!("Проверка {} — прогоняй её до Review.", p.detail),
        RET_CHECK => format!("{} — прогоняй проверки проекта до Review.", store::clip(&p.why, 160)),
        RET_REVIEW if !p.detail.is_empty() => format!("Независимое ревью отклоняло: {}.", store::clip(p.detail.trim_end_matches('.'), 180)),
        RET_MERGE => format!("Слияние с базой не проходило ({}) — вливай базу в ветку раньше.", store::clip(&p.why, 140)),
        _ => format!("{}: {}.", kind_label(&p.kind), store::clip(p.why.trim_end_matches('.'), 180)),
    };
    format!("{what}{fixed}")
}

/// Задание дешёвой модели: урок читают только модели — по-английски.
pub(crate) const LESSON_SYSTEM: &str = "A coding agent's task was sent back for rework and then fixed. Write ONE lesson for future agents of this project: one line in English, up to 200 characters, how not to repeat it. Only from the facts below.";

/// Урок дешёвой моделью маршрутизатора (с потолком ответа); нет модели или ответа — `None`.
async fn cheap_lesson(desk: &Desk, p: &PendingReturn, files: &[String]) -> Option<String> {
    if !desk.config().router.enabled {
        return None;
    }
    let target = crate::cliproxy::cliproxy_target(&*desk.env).ok()?;
    let input = format!("Return kind: {}\nReason: {}\nDetails: {}\nThe fix touched files: {}", kind_label(&p.kind), p.why, p.detail, if files.is_empty() { "—".into() } else { files.iter().take(12).cloned().collect::<Vec<_>>().join(", ") });
    for m in desk.config().router.models.iter().take(2) {
        let body = json!({
            "model": m,
            "max_tokens": LESSON_TOKENS,
            "temperature": 0,
            "messages": [
                { "role": "system", "content": LESSON_SYSTEM },
                { "role": "user", "content": input },
            ],
        });
        if let Ok(text) = crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, std::time::Duration::from_secs(20)).await {
            let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").trim_start_matches(['-', '*', ' ']).to_string();
            if !line.is_empty() {
                return Some(store::clip(&line, 300));
            }
        }
    }
    None
}

/// Задача ушла в Done: возвраты без урока — урок от панели; отказы ревью — разобрать; коммит слияния.
pub fn on_finish(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task, merged: bool) {
    let (desk, pid, t) = (desk.clone(), ctx.id.clone(), t.clone());
    tokio::spawn(async move { finish(&desk, &pid, &t, merged).await });
}

pub async fn finish(desk: &Desk, pid: &str, t: &Task, merged: bool) {
    let pending = update(desk, pid, |f| f.pending.remove(&t.id)).unwrap_or_default();
    let (Some(repo), Some(branch)) = (t.repo.clone(), t.branch.clone()) else { return };
    let repo = PathBuf::from(repo);
    let head = rev(&repo.to_string_lossy(), &branch).await;
    if merged {
        // По одному уроку на вид возврата — последний возврат этого вида, если урока не было.
        let mut by_kind: BTreeMap<String, PendingReturn> = BTreeMap::new();
        for p in pending.into_iter().filter(|p| !p.lesson) {
            by_kind.insert(p.kind.clone(), p);
        }
        for p in by_kind.into_values().take(2) {
            let files = match (&p.head, &head) {
                (Some(a), Some(b)) => agent_changes(&repo, a, b).await.1,
                _ => vec![],
            };
            let text = match crate::model_router::spend_as(pid, "service/qa", cheap_lesson(desk, &p, &files)).await {
                Some(l) => l,
                None => fallback_lesson(&p, &files),
            };
            super::brief::add_lessons_from(desk, pid, Some(&t.id), Some(&source(Some(t), &p.kind)), &[text]).await;
        }
    }
    let merge = match (&t.base_branch, merged) {
        (Some(base), true) => merge_commit(&repo, base, &t.id).await,
        _ => None,
    };
    resolve(desk, pid, &t.id, &repo, head.as_deref(), true, merge).await;
}

/// Коммит слияния задачи в базе (`engine::finish` пишет «Задача <id>: …»).
async fn merge_commit(repo: &Path, base: &str, id: &str) -> Option<String> {
    let log = gitops::git(repo, &["log", "-n", "200", "--format=%H%x09%s", base]).await.ok()?;
    let prefix = format!("Задача {id}:");
    log.lines().find_map(|l| l.split_once('\t').filter(|(_, s)| s.starts_with(&prefix)).map(|(h, _)| h.to_string()))
}

// ---------- точность ревью ----------

/// Пути файлов из замечания ревьюера: `src/a.rs:42`, `web/App.tsx`, «в файле x.py».
pub fn problem_paths(problem: &str) -> Vec<String> {
    problem
        .split(|c: char| c.is_whitespace() || matches!(c, '`' | '«' | '»' | '"' | '\'' | '(' | ')' | ',' | ';' | '[' | ']'))
        .map(|w| w.trim_end_matches(['.', ':', '—']))
        .map(|w| w.split(':').next().unwrap_or(w))
        .filter(|w| {
            let has_ext = w.rsplit_once('.').is_some_and(|(a, e)| !a.is_empty() && (1..=6).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()));
            (w.contains('/') || has_ext) && w.chars().all(|c| c.is_alphanumeric() || "/._-".contains(c)) && !w.starts_with("http")
        })
        .map(|w| w.trim_start_matches("./").to_string())
        .collect()
}

/// Отказ ревью по делу или ложная тревога: что агент поменял после него.
pub fn classify(problems: &[String], commits: usize, files: &[String]) -> (&'static str, String) {
    if commits == 0 || files.is_empty() {
        return (OUT_FALSE, "после отказа правок не было".into());
    }
    let paths: Vec<String> = problems.iter().flat_map(|p| problem_paths(p)).collect();
    if paths.is_empty() {
        return (OUT_VALID, format!("замечания без файлов, агент поправил {} файл(ов)", files.len()));
    }
    let hit: Vec<&String> = files.iter().filter(|f| paths.iter().any(|p| f.as_str() == p || f.ends_with(&format!("/{p}")) || p.ends_with(&format!("/{}", f)))).collect();
    if hit.is_empty() {
        (OUT_FALSE, format!("правки мимо замечаний ({})", files.iter().take(3).cloned().collect::<Vec<_>>().join(", ")))
    } else {
        (OUT_VALID, format!("поправлены файлы из замечаний: {}", hit.iter().take(3).map(|s| s.as_str()).collect::<Vec<_>>().join(", ")))
    }
}

/// Разобрать отказы ревью задачи, исход которых ясен (следующее ревью или Done).
async fn resolve(desk: &Desk, pid: &str, id: &str, repo: &Path, head: Option<&str>, done: bool, merge: Option<String>) {
    let open: Vec<(usize, ReviewRec)> = load(desk, pid).reviews.into_iter().enumerate().filter(|(_, r)| r.task == id && r.outcome == OUT_PENDING).collect();
    let mut decided = Vec::new();
    for (i, r) in open {
        let (commits, files) = match (r.head.as_deref(), head) {
            (Some(a), Some(b)) => agent_changes(repo, a, b).await,
            _ => (0, vec![]),
        };
        let (out, mut note) = classify(&r.problems, commits, &files);
        if out == OUT_FALSE && done {
            note = format!("{note}; задачу влили поверх отказа");
        }
        decided.push((i, out, note));
    }
    update(desk, pid, |f| {
        for (i, out, note) in decided {
            if let Some(r) = f.reviews.get_mut(i).filter(|r| r.task == id && r.outcome == OUT_PENDING) {
                r.outcome = out.into();
                r.note = note;
            }
        }
        if let Some(m) = merge {
            if let Some(r) = f.reviews.iter_mut().rev().find(|r| r.task == id) {
                r.merge = Some(m);
            }
        }
    });
}

/// Ревью состоялось (не `note`): прежние отказы задачи разобрать, это — записать.
pub async fn on_review(desk: &Desk, pid: &str, t: &Task, r: &ReviewResult) {
    if r.note.is_some() {
        return;
    }
    let (Some(repo), Some(branch)) = (t.repo.clone(), t.branch.clone()) else { return };
    let head = rev(&repo, &branch).await;
    resolve(desk, pid, &t.id, Path::new(&repo), head.as_deref(), false, None).await;
    let rec = ReviewRec {
        t: now_millis(),
        task: t.id.clone(),
        number: t.number,
        model: r.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "по умолчанию".into()),
        outcome: if r.ok { OUT_PASS } else { OUT_PENDING }.into(),
        problems: r.problems.iter().map(|p| store::clip(p, 400)).collect(),
        severity: r.severity.clone(),
        repo,
        base: t.base_branch.clone().unwrap_or_default(),
        branch,
        head,
        ..ReviewRec::default()
    };
    update(desk, pid, |f| f.reviews.push(rec));
}

/// Откаты слияний в базе: «This reverts commit <слияние>». Не чаще раза в 10 минут.
pub async fn scan_reverts(desk: &Desk, pid: &str, force: bool) {
    let f = load(desk, pid);
    if !force && now_millis() - f.revert_scan < 10 * 60_000 {
        return;
    }
    let mut targets: HashMap<(String, String), Vec<String>> = HashMap::new();
    for r in f.reviews.iter().filter(|r| r.miss.is_none() && r.outcome == OUT_PASS && now_millis() - r.t < 60 * DAY_MS) {
        if let Some(m) = &r.merge {
            targets.entry((r.repo.clone(), r.base.clone())).or_default().push(m.clone());
        }
    }
    let mut reverted: BTreeSet<String> = BTreeSet::new();
    for ((repo, base), merges) in targets {
        let Ok(log) = gitops::git(Path::new(&repo), &["log", "-n", "500", "--format=%B%x00", &base]).await else { continue };
        for m in merges {
            if log.contains(&format!("reverts commit {m}")) || log.contains(&format!("reverts commit {}", &m[..m.len().min(12)])) {
                reverted.insert(m);
            }
        }
    }
    update(desk, pid, |f| {
        f.revert_scan = now_millis();
        for r in f.reviews.iter_mut().filter(|r| r.miss.is_none() && r.merge.as_ref().is_some_and(|m| reverted.contains(m))) {
            r.miss = Some(MISS_REVERT.into());
            r.note = "ревью пропустило, слияние потом откатили".into();
        }
    });
}

/// Сводка точности: по проекту или модели.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Precision {
    pub key: String,
    pub reviews: u64,
    pub passes: u64,
    pub rejections: u64,
    pub valid: u64,
    pub false_alarms: u64,
    /// Отказы, исход которых ещё не ясен.
    pub pending: u64,
    /// Прошли ревью, но потом упала проверка или слияние откатили.
    pub misses: u64,
    /// Доля отказов по делу среди разобранных, 0..1.
    pub valid_rate: Option<f64>,
    pub false_rate: Option<f64>,
}

impl Precision {
    fn add(&mut self, r: &ReviewRec) {
        self.reviews += 1;
        match r.outcome.as_str() {
            OUT_PASS => self.passes += 1,
            OUT_VALID => self.valid += 1,
            OUT_FALSE => self.false_alarms += 1,
            _ => self.pending += 1,
        }
        if r.outcome != OUT_PASS {
            self.rejections += 1;
        }
        if r.miss.is_some() {
            self.misses += 1;
        }
    }

    fn finish(mut self) -> Precision {
        let decided = self.valid + self.false_alarms;
        if decided > 0 {
            self.valid_rate = Some(self.valid as f64 / decided as f64);
            self.false_rate = Some(self.false_alarms as f64 / decided as f64);
        }
        self
    }
}

/// Сводка за срок: по проекту и по моделям ревьюера.
pub fn precision(reviews: &[ReviewRec], since: i64) -> (Precision, Vec<Precision>) {
    let mut all = Precision { key: "проект".into(), ..Precision::default() };
    let mut by: BTreeMap<String, Precision> = BTreeMap::new();
    for r in reviews.iter().filter(|r| r.t >= since) {
        all.add(r);
        by.entry(r.model.clone()).or_insert_with(|| Precision { key: r.model.clone(), ..Precision::default() }).add(r);
    }
    let mut models: Vec<Precision> = by.into_values().map(Precision::finish).collect();
    models.sort_by_key(|m| std::cmp::Reverse(m.reviews));
    (all.finish(), models)
}

/// Подсказка в настройках, когда данных хватает.
pub fn hint(p: &Precision) -> Option<String> {
    let rate = p.valid_rate?;
    (p.reviews >= ENOUGH_REVIEWS).then(|| format!("ревью находит реальные проблемы в {}% отказов — можно включить «для крупных правок»", (rate * 100.0).round() as u64))
}

/// `GET /api/p/:pid/board/qa/precision?days=90`
async fn route_precision(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    scan_reverts(&desk, &pid, false).await;
    let days: i64 = q.get("days").and_then(|d| d.parse().ok()).unwrap_or(90).clamp(1, 3650);
    let f = load(&desk, &pid);
    let (project, models) = precision(&f.reviews, now_millis() - days * DAY_MS);
    let recent: Vec<&ReviewRec> = f.reviews.iter().rev().filter(|r| r.outcome != OUT_PASS || r.miss.is_some()).take(10).collect();
    Ok(Json(json!({ "days": days, "hint": hint(&project), "enough": project.reviews >= ENOUGH_REVIEWS, "project": project, "models": models, "recent": recent })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/qa/precision", get(route_precision))
}

#[cfg(test)]
#[path = "qa_tests.rs"]
mod tests;
