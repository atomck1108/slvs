//! Отчёт владельцу за сутки: по каждому проекту со своей доской — что сделано, что встало и почему,
//! что ждало владельца и сколько, расходы по проектам, задачам и моделям (5 самых дорогих задач),
//! превышения бюджета, пробуждения куратора, предупреждения о кэше промптов.
//!
//! Раз в день в заданное время (`digest.time` настроек «Цены моделей», по умолчанию 09:00 местного) и
//! кнопкой «Отчёт сейчас» на странице «Лимиты». Доставка: карточка в «Ждут решения» (ссылка на отчёт)
//! и push на телефон с короткой версией. История — `DATA_DIR/digests.jsonl` (последние [`KEEP`]),
//! смотрится на странице «Лимиты». Только читает метрики и доску — по умолчанию включён.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::budget::usd;
use super::metrics::{self, CacheWarning, Ev, Rec, DAY_MS};
use super::prices::CostSettings;
use super::store::BoardFile;
use crate::app::{ApiError, AppState};
use crate::Desk;

pub const FILE: &str = "digests.jsonl";
pub const KEEP: usize = 60;
const TOP: usize = 5;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub task: String,
    pub number: u64,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    pub cost: f64,
    /// Ждал владельца, мс.
    #[serde(skip_serializing_if = "is_zero")]
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
}

fn is_zero(x: &u64) -> bool {
    *x == 0
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelSpend {
    pub model: String,
    pub cost: f64,
    pub tokens: u64,
    pub turns: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectDigest {
    pub id: String,
    pub name: String,
    pub done: Vec<Item>,
    pub failed: Vec<Item>,
    pub stuck: Vec<Item>,
    /// Задачи, ждавшие владельца (разрешение, вопрос), — сколько.
    pub waited: Vec<Item>,
    /// Что ждёт владельца прямо сейчас («Ждут решения»).
    pub pending: Vec<String>,
    pub spent: f64,
    /// Из `spent` — настоящая стоимость провайдера.
    pub exact: f64,
    pub curator: f64,
    pub by_model: Vec<ModelSpend>,
    pub top: Vec<Item>,
    pub over_budget: Vec<Item>,
    pub wakes: BTreeMap<String, u64>,
    pub cache: Vec<CacheWarning>,
}

impl ProjectDigest {
    pub fn quiet(&self) -> bool {
        self.done.is_empty() && self.failed.is_empty() && self.stuck.is_empty() && self.waited.is_empty() && self.pending.is_empty() && self.spent == 0.0
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Digest {
    pub id: String,
    /// Когда собран (ISO).
    pub at: String,
    /// Местный день отчёта (`YYYY-MM-DD`) — для графика сборки.
    pub day: String,
    /// Собран по графику (иначе кнопкой).
    pub auto: bool,
    pub from: i64,
    pub to: i64,
    pub projects: Vec<ProjectDigest>,
    pub spent: f64,
    pub usd_rub: Option<f64>,
    /// Коротко — для push.
    pub short: String,
}

/// Отчёт по одному проекту за сутки до `now` из журнала метрик (`recs` — уже с ценами) и доски.
pub fn build_project(id: &str, name: &str, recs: &[Rec], board: &BoardFile, cfg: &CostSettings, pending: Vec<String>, now: i64) -> ProjectDigest {
    let from = now - DAY_MS;
    let f = metrics::fold(recs, from, now);
    let all = metrics::fold(recs, 0, now);
    let mut d = ProjectDigest { id: id.into(), name: name.into(), pending, curator: f.curator.cost, ..ProjectDigest::default() };
    let item = |s: &metrics::TaskStats| Item { task: s.id.clone(), number: s.number, title: s.title.clone(), cost: s.tokens.cost, ..Item::default() };
    d.spent = f.curator.cost;
    d.exact = f.curator.exact;
    for s in f.tasks.values() {
        d.spent += s.tokens.cost;
        d.exact += s.tokens.exact;
        let bt = board.task(&s.id);
        match s.outcome.as_deref() {
            Some("done") => d.done.push(item(s)),
            Some(o @ ("failed" | "cancelled")) => {
                let why = bt.and_then(|t| t.blocked_reason.clone()).or_else(|| s.last_note.clone()).unwrap_or_else(|| if o == "failed" { "автопуть встал".into() } else { "остановлена".into() });
                d.failed.push(Item { reason: why, ..item(s) });
            }
            _ => {}
        }
        if s.time.owner > 0 {
            d.waited.push(Item { ms: s.time.owner, ..item(s) });
        }
        if s.tokens.cost > 0.0 {
            d.top.push(item(s));
        }
    }
    // Встали: активные задачи, которые не работают и не в очереди.
    for t in board.tasks.iter().filter(|t| matches!(t.status.as_str(), "planning" | "running" | "review")) {
        let ps = t.phase_status.as_deref().unwrap_or("");
        let by_budget = t.frozen && t.budget_track.as_ref().is_some_and(|tr| tr.card.is_some());
        let reason = if by_budget {
            "пауза по бюджету — ждёт решения владельца".to_string()
        } else if t.frozen {
            if t.curator { "делает куратор" } else { "заморожена" }.to_string()
        } else if matches!(ps, "blocked" | "exited" | "failed") {
            t.blocked_reason.clone().unwrap_or_else(|| match ps {
                "blocked" => "ждёт решения".into(),
                "failed" => "ход закончился ошибкой".into(),
                _ => "сессия закрыта".into(),
            })
        } else {
            continue;
        };
        let cost = all.tasks.get(&t.id).map_or(0.0, |s| s.tokens.cost);
        d.stuck.push(Item { task: t.id.clone(), number: t.number, title: t.title.clone(), reason, cost, ..Item::default() });
    }
    for t in board.tasks.iter() {
        let Some(budget) = t.budget else { continue };
        let spent = all.tasks.get(&t.id).map_or(0.0, |s| s.tokens.cost);
        if spent >= budget {
            d.over_budget.push(Item { task: t.id.clone(), number: t.number, title: t.title.clone(), cost: spent, budget: Some(budget), ..Item::default() });
        }
    }
    let mut models: BTreeMap<String, ModelSpend> = BTreeMap::new();
    for r in recs.iter().filter(|r| r.t >= from && r.t <= now) {
        if let Ev::Turn(t) = &r.ev {
            let m = models.entry(t.model.clone()).or_insert_with(|| ModelSpend { model: t.model.clone(), ..ModelSpend::default() });
            m.cost += t.cost.unwrap_or(0.0);
            m.tokens += t.input + t.output + t.cache_read + t.cache_write;
            m.turns += 1;
        }
    }
    d.by_model = models.into_values().collect();
    d.by_model.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.tokens.cmp(&a.tokens)));
    d.top.sort_by(|a, b| b.cost.total_cmp(&a.cost));
    d.top.truncate(TOP);
    d.waited.sort_by_key(|w| std::cmp::Reverse(w.ms));
    d.wakes = f.wakes.clone();
    d.cache = metrics::cache_warnings(&f, &cfg.cache);
    d
}

/// Короткая версия для push и карточки «Ждут решения» — на языке панели.
pub fn short(projects: &[ProjectDigest], spent: f64, rate: Option<f64>, lang: crate::i18n::Lang) -> String {
    let n = |f: fn(&ProjectDigest) -> usize| projects.iter().map(f).sum::<usize>();
    let (done, failed, stuck, pending, over) = (n(|p| p.done.len()), n(|p| p.failed.len()), n(|p| p.stuck.len()), n(|p| p.pending.len()), n(|p| p.over_budget.len()));
    let money = match rate {
        Some(r) => format!("{} (≈{:.0} ₽)", usd(spent), spent * r),
        None => usd(spent),
    };
    let tr = |ru, en| lang.tr(ru, en);
    let mut parts = vec![format!("{} {money}", tr("потрачено", "spent")), format!("{} {done}", tr("готово", "done"))];
    if failed > 0 {
        parts.push(format!("{} {failed}", tr("не вышло", "failed")));
    }
    if stuck > 0 {
        parts.push(format!("{} {stuck}", tr("стоят", "stuck")));
    }
    if pending > 0 {
        parts.push(format!("{} {pending}", tr("ждут вас", "waiting for you")));
    }
    if over > 0 {
        parts.push(format!("{} {over}", tr("сверх бюджета", "over budget")));
    }
    let cache: usize = n(|p| p.cache.len());
    if cache > 0 {
        parts.push(match lang {
            crate::i18n::Lang::Ru => format!("кэш не работает в {cache} сесс."),
            crate::i18n::Lang::En => format!("cache not working in {cache} sessions"),
        });
    }
    format!("{}: {}", tr("За сутки", "Last 24 hours"), parts.join(" · "))
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Отчёты, новые первыми.
pub fn history(data_dir: &Path) -> Vec<Digest> {
    let text = std::fs::read_to_string(file(data_dir)).unwrap_or_default();
    let mut v: Vec<Digest> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    v.reverse();
    v.truncate(KEEP);
    v
}

fn save(data_dir: &Path, d: &Digest) -> anyhow::Result<()> {
    let line = serde_json::to_string(d)?;
    let mut lines: Vec<String> = std::fs::read_to_string(file(data_dir)).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(String::from).collect();
    if lines.len() < KEEP {
        // Обычный случай — дописать строку.
        std::fs::create_dir_all(data_dir)?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file(data_dir))?;
        f.write_all((line + "\n").as_bytes())?;
    } else {
        lines.push(line);
        let n = lines.len();
        let body: String = lines.drain(n - KEEP..).map(|l| l + "\n").collect();
        crate::project_store::write_atomic_private(&file(data_dir), &body)?;
    }
    Ok(())
}

/// Собрать отчёт по всем проектам со своей доской.
pub fn collect(desk: &Desk, auto: bool) -> Digest {
    let now = crate::util::now_millis();
    let cfg = desk.board.metrics.cost();
    let pending = desk.approvals.pending();
    let mut projects = Vec::new();
    for pid in desk.config().project_ids() {
        if !super::native(&desk.config(), &pid) || !desk.board.stored(&pid) {
            continue;
        }
        let waiting: Vec<String> = pending
            .iter()
            .filter(|a| a.project_id == pid && a.kind != crate::approvals::ApprovalKind::Report)
            .map(|a| {
                let mins = crate::util::parse_date_ms(&a.created_at).map(|t| (now - t).max(0) / 60_000).unwrap_or(0);
                format!("{} — {} (ждёт {})", a.title(), super::store::clip(&a.summary, 120), wait_text(mins))
            })
            .collect();
        let p = build_project(&pid, &super::budget::project_name(desk, &pid), &desk.board.metrics.snapshot(&pid), &desk.board.get(&pid), &cfg, waiting, now);
        projects.push(p);
    }
    let spent = projects.iter().map(|p| p.spent).sum();
    let rate = cfg.rate();
    let at = crate::util::iso_now();
    Digest {
        id: unique_id(now),
        day: chrono::Local::now().format("%Y-%m-%d").to_string(),
        auto,
        from: now - DAY_MS,
        to: now,
        short: short(&projects, spent, rate, desk.config().lang),
        projects,
        spent,
        usd_rub: rate,
        at,
    }
}

/// Номер отчёта: время в мс и счётчик — два отчёта в одну миллисекунду не совпадают (карточка
/// второго иначе не добавлялась: `approvals.add` молча пропускает знакомый id).
fn unique_id(now: i64) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{now}-{}", SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

fn wait_text(mins: i64) -> String {
    if mins < 60 {
        format!("{mins} мин")
    } else {
        format!("{} ч {} мин", mins / 60, mins % 60)
    }
}

/// Собрать, сохранить и доставить: карточка «Ждут решения» и push.
pub async fn deliver(desk: &Arc<Desk>, auto: bool) -> anyhow::Result<Digest> {
    let lang = desk.config().lang;
    let d = collect(desk, auto);
    save(&desk.paths.data_dir, &d)?;
    let card = format!("digest-{}", d.id);
    let url = format!("#/limits?digest={}", d.id);
    let req = crate::claude_api::ApprovalRequest {
        request_id: card.clone(),
        session_id: String::new(),
        project_id: String::new(),
        task_key: None,
        session_title: format!("{} {}", d.projects.len(), lang.tr("проект(ов)", "project(s)")),
        tool_name: lang.tr("Отчёт", "Report").into(),
        what: d.short.clone(),
        url: url.clone(),
        tag: "digest".into(),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = crate::approvals::Approval::from_request(&req, lang.tr("Все проекты", "All projects").into());
    a.kind = crate::approvals::ApprovalKind::Report;
    a.url = url.clone();
    a.agent = String::new();
    // Прежний непрочитанный отчёт — прочитан: в «Ждут решения» только свежий.
    for old in desk.approvals.pending().into_iter().filter(|x| x.kind == crate::approvals::ApprovalKind::Report) {
        let _ = desk.approvals.resolve(&old.id, crate::approvals::ApprovalState::Expired, "ui");
    }
    desk.approvals.add(a);
    if auto {
        let msg = crate::types::PushMessage { title: lang.tr("Отчёт за сутки", "Daily report").into(), body: d.short.clone(), url, tag: "digest".into() };
        desk.push.notify(&msg, None, false).await;
    }
    Ok(d)
}

/// График: раз в день после `digest.time` (местное), если включено.
pub async fn run_loop(desk: Arc<Desk>) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let cfg = desk.board.metrics.cost().digest;
        if !cfg.enabled {
            continue;
        }
        let now = chrono::Local::now();
        let (h, m) = cfg.hm();
        use chrono::Timelike;
        if (now.hour(), now.minute()) < (h, m) {
            continue;
        }
        let today = now.format("%Y-%m-%d").to_string();
        if history(&desk.paths.data_dir).iter().any(|d| d.auto && d.day == today) {
            continue;
        }
        if let Err(e) = deliver(&desk, true).await {
            tracing::warn!("отчёт за сутки: {e:#}");
        }
    }
}

// ---------- HTTP ----------

/// `GET /api/digests` — история и настройки.
async fn route_list(State(desk): State<AppState>) -> Response {
    let cfg = desk.board.metrics.cost();
    Json(json!({ "digests": history(&desk.paths.data_dir), "settings": cfg.digest, "usdRub": cfg.rate() })).into_response()
}

/// `POST /api/digests/now` — «Отчёт сейчас».
async fn route_now(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let d = deliver(&desk, false).await.map_err(|e| ApiError::new(500, format!("{e:#}")))?;
    Ok(Json(d).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/digests", get(route_list)).route("/api/digests/now", post(route_now))
}
