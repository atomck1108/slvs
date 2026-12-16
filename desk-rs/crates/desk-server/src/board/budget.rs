//! Бюджет задачи доски, размер S/M/L и кэш промптов между ходами.
//!
//! У задачи может быть бюджет `budget` ($). Потрачено — сумма стоимости её ходов по текущим ценам
//! (`prices.rs`; настоящая стоимость BotHub — как записана). Пороги — настройка проекта:
//! - `warnPct` (80 %): заметка куратору и агенту (в сообщении следующей фазы): «осталось ~$X, доведи до
//!   результата или сократи объём»;
//! - `pausePct` (100 %): задача замораживается **между ходами** (ход, в котором перешли порог, уже
//!   закончился; идущий ход не прерывается), владельцу — карточка «Ждут решения» и push: «продолжить
//!   (+$Y) / остановить». Те же кнопки — на странице задачи (карточка живёт в памяти до перезапуска).
//!
//! Куратор поднимает бюджет сам (`set_budget`) только в пределах `curatorMayRaiseBudget` проекта
//! (по умолчанию до +50 % от исходного, один раз); больше — просит владельца.
//!
//! Настройки проекта (ключ `budget` записи `projects.json`, страница «Настройки проекта», действуют сразу):
//! `{ "defaultTask": 3, "warnPct": 80, "pausePct": 100, "curatorMayRaiseBudget": { "pct": 50, "times": 1 } }`.
//! Без бюджета у задачи ничего не происходит: проекты без настройки ведут себя как раньше.
//!
//! Кэш промптов: после каждого хода сессии задачи доля чтения из кэша за последние `window` ходов
//! (не раньше `minTurns`) ниже порога — один раз на сессию запись `cache` в истории задачи.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use axum::body::Bytes;
use axum::extract::{Path as AxPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::Task;
use crate::app::{ApiError, AppState};
use crate::approvals::{Approval, ApprovalKind, ApprovalState, Claim, DecideReply};
use crate::Desk;

/// Ключ записи проекта; действует на лету (без перезапуска).
pub const LIVE_KEY: &str = "budget";

/// Настройки бюджета проекта.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetCfg {
    /// Бюджет новой задачи, $; `None` — без бюджета.
    pub default_task: Option<f64>,
    pub warn_pct: f64,
    pub pause_pct: f64,
    /// Насколько куратор может поднять бюджет сам, % от исходного; 0 — не может.
    pub curator_raise_pct: f64,
    /// Сколько раз.
    pub curator_raise_times: u32,
}

impl Default for BudgetCfg {
    fn default() -> Self {
        BudgetCfg { default_task: None, warn_pct: 80.0, pause_pct: 100.0, curator_raise_pct: 50.0, curator_raise_times: 1 }
    }
}

fn money(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches('$').replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite() && *x > 0.0)
}

impl BudgetCfg {
    pub fn from_entry(e: &Value) -> BudgetCfg {
        let b = &e[LIVE_KEY];
        let d = BudgetCfg::default();
        let pct = |k: &str, def: f64| b.get(k).and_then(Value::as_f64).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(def);
        let raise = &b["curatorMayRaiseBudget"];
        let (rp, rt) = match raise {
            Value::Bool(false) => (0.0, 0),
            Value::Number(n) => (n.as_f64().unwrap_or(d.curator_raise_pct).max(0.0), d.curator_raise_times),
            Value::Object(_) => (
                raise.get("pct").and_then(Value::as_f64).unwrap_or(d.curator_raise_pct).max(0.0),
                raise.get("times").and_then(Value::as_u64).map(|n| n as u32).unwrap_or(d.curator_raise_times),
            ),
            _ => (d.curator_raise_pct, d.curator_raise_times),
        };
        let warn = pct("warnPct", d.warn_pct);
        BudgetCfg { default_task: money(b.get("defaultTask")), warn_pct: warn, pause_pct: pct("pausePct", d.pause_pct).max(warn), curator_raise_pct: rp, curator_raise_times: rt }
    }
}

pub fn get_cfg(desk: &Desk, pid: &str) -> BudgetCfg {
    super::tuning::entry(desk, pid).map(|e| BudgetCfg::from_entry(&e)).unwrap_or_default()
}

/// Что уже сделано по бюджету задачи (поле `budgetTrack` задачи).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Track {
    /// При каком бюджете уже предупредили о `warnPct` (новый бюджет — новое предупреждение).
    pub warned_at: Option<f64>,
    /// При каком бюджете остановили задачу.
    pub paused_at: Option<f64>,
    /// Исходный бюджет (от него — предел куратора).
    pub base: Option<f64>,
    pub curator_raises: u32,
    /// Карточка владельцу и прибавка «продолжить (+$Y)».
    pub card: Option<String>,
    pub raise: Option<f64>,
    /// Заметка агенту в следующую фазу (о `warnPct`).
    pub agent_note: Option<String>,
}

/// Что делать после хода.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    None,
    Warn { left: f64 },
    Pause { raise: f64 },
}

/// Решение по бюджету: потрачено `spent` при бюджете `budget` и отметках `track`.
pub fn decide(cfg: &BudgetCfg, budget: f64, spent: f64, track: &Track) -> Step {
    if budget <= 0.0 {
        return Step::None;
    }
    let pct = spent / budget * 100.0;
    if pct >= cfg.pause_pct && track.paused_at != Some(budget) {
        return Step::Pause { raise: raise_step(track.base.unwrap_or(budget)) };
    }
    if pct >= cfg.warn_pct && pct < cfg.pause_pct && track.warned_at != Some(budget) {
        return Step::Warn { left: (budget - spent).max(0.0) };
    }
    Step::None
}

/// «Продолжить (+$Y)»: половина исходного бюджета, не меньше $0.50, до центов.
pub fn raise_step(base: f64) -> f64 {
    ((base * 0.5).max(0.5) * 100.0).round() / 100.0
}

pub fn usd(x: f64) -> String {
    if x >= 10.0 {
        format!("${x:.0}")
    } else {
        format!("${x:.2}")
    }
}

// ---------- после хода ----------

fn cache_warned() -> &'static Mutex<HashSet<String>> {
    static W: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Ход сессии закончился (из `metrics::on_turn`, ход уже в журнале).
pub fn after_turn(desk: &Arc<Desk>, pid: &str, task: Option<&str>, session: &str) {
    let Some(task) = task else { return };
    let stats = desk.board.metrics.task_stats(pid, task);
    // Кэш промптов: один раз на сессию.
    if let Some(c) = stats.sessions.iter().find(|c| c.session == session && c.low) {
        if cache_warned().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string()) {
            let pct = (c.recent.unwrap_or(0.0) * 100.0).round();
            desk.board.log(pid, task, "cache", &format!("кэш промптов почти не работает: {pct}% входа из кэша за последние ходы ({} ходов) — что-то меняет начало промпта", c.turns));
        }
    }
    let Ok(t) = desk.board.task(pid, task) else { return };
    let Some(budget) = t.budget else { return };
    let cfg = get_cfg(desk, pid);
    let track = t.budget_track.clone().unwrap_or_default();
    match decide(&cfg, budget, stats.tokens.cost, &track) {
        Step::None => {}
        Step::Warn { left } => warn(desk, pid, &t, budget, stats.tokens.cost, left),
        Step::Pause { raise } => pause(desk, pid, &t, budget, stats.tokens.cost, raise),
    }
}

fn warn(desk: &Arc<Desk>, pid: &str, t: &Task, budget: f64, spent: f64, left: f64) {
    let text = format!("Бюджет задачи: потрачено {} из {}, осталось ~{} — доведи до результата или сократи объём.", usd(spent), usd(budget), usd(left));
    let _ = desk.board.update_task(pid, &t.id, |t| {
        let tr = t.budget_track.get_or_insert_with(Track::default);
        tr.warned_at = Some(budget);
        tr.agent_note = Some(text.clone());
    });
    desk.board.log(pid, &t.id, "budget", &format!("потрачено {} из {} ({}%)", usd(spent), usd(budget), (spent / budget * 100.0).round()));
    let (d, p, id) = (desk.clone(), pid.to_string(), t.id.clone());
    let note = format!("бюджет: потрачено {} из {}, осталось ~{} — доведи до результата или сократи объём (агенту сказано в следующей фазе).", usd(spent), usd(budget), usd(left));
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move { super::session::curator_note(&d, &p, &id, &note, false).await });
    }
    super::session::changed(desk, pid);
}

pub fn project_name(desk: &Desk, pid: &str) -> String {
    desk.config().project(pid).map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| pid.to_string())
}

fn card_id(pid: &str, id: &str, budget: f64) -> String {
    format!("budget-{pid}-{id}-{}", (budget * 100.0).round() as i64)
}

fn pause(desk: &Arc<Desk>, pid: &str, t: &Task, budget: f64, spent: f64, raise: f64) {
    let card = card_id(pid, &t.id, budget);
    // Заморозка между ходами: ход уже закончен, сессию не трогаем — автопуть и очередь стоят.
    let _ = desk.board.update_task(pid, &t.id, |t| {
        t.frozen = true;
        let tr = t.budget_track.get_or_insert_with(Track::default);
        tr.paused_at = Some(budget);
        tr.card = Some(card.clone());
        tr.raise = Some(raise);
        if tr.base.is_none() {
            tr.base = Some(budget);
        }
    });
    let what = format!("потратила бюджет {}: потрачено {} — задача на паузе, решает владелец", usd(budget), usd(spent));
    desk.board.log(pid, &t.id, "budget", &what);
    super::session::changed(desk, pid);
    let project_name = project_name(desk, pid);
    let req = crate::claude_api::ApprovalRequest {
        request_id: card.clone(),
        session_id: String::new(),
        project_id: pid.into(),
        task_key: Some(super::session::task_key(&t.id)),
        session_title: format!("#{} «{}»", t.number, super::store::clip(&t.title, 80)),
        tool_name: "Бюджет".into(),
        what: format!("Задача #{} потратила бюджет {} ({}): продолжить (+{}) / остановить", t.number, usd(budget), usd(spent), usd(raise)),
        url: format!("#/p/{pid}/board?task={}", t.number),
        tag: format!("budget:{pid}:{}", t.id),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, project_name);
    a.kind = ApprovalKind::Budget;
    a.url = req.url.clone();
    a.agent = String::new();
    if let Some(a) = desk.approvals.add(a) {
        let d = desk.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { d.push.send_json(&crate::approvals::push_new_payload(&a), None).await });
        }
    }
    let (d, p, id) = (desk.clone(), pid.to_string(), t.id.clone());
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move { super::session::curator_note(&d, &p, &id, &format!("{what}. Не размораживай: бюджет поднимает владелец (или ты — set_budget в пределах настройки проекта)."), super::wake::Wake::Act).await });
    }
}

/// Владелец: продолжить (+прибавка) или остановить. `by` — `ui`, `phone`, `pc`, `page`.
pub async fn resolve(desk: &Arc<Desk>, pid: &str, id: &str, go_on: bool, by: &str) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    let tr = t.budget_track.clone().unwrap_or_default();
    if let Some(card) = &tr.card {
        let state = if go_on { ApprovalState::Allowed } else { ApprovalState::Denied };
        if let Claim::Won(a) = desk.approvals.resolve(card, state, by) {
            crate::approvals::push_resolved(desk, a);
        }
    }
    if go_on {
        let budget = t.budget.unwrap_or(0.0) + tr.raise.unwrap_or_else(|| raise_step(tr.base.or(t.budget).unwrap_or(1.0)));
        let budget = (budget * 100.0).round() / 100.0;
        desk.board.update_task(pid, id, |t| {
            t.budget = Some(budget);
            let tr = t.budget_track.get_or_insert_with(Track::default);
            tr.card = None;
            tr.raise = None;
        })?;
        desk.board.log(pid, id, "budget", &format!("владелец продолжил: бюджет {}", usd(budget)));
        super::engine::freeze_task(desk, pid, id, false).await?;
        // Ход фазы закончился до паузы — автопуть продолжает с того же места.
        let t = desk.board.task(pid, id)?;
        if t.phase_status.as_deref() == Some("ready") && t.pending_phase.is_none() {
            tokio::spawn(super::engine::auto_advance(desk.clone(), pid.to_string(), id.to_string(), t.last_report.unwrap_or_default()));
        }
        super::session::curator_note(desk, pid, id, &format!("владелец поднял бюджет до {} — задача продолжает", usd(budget)), false).await;
        Ok(json!({ "ok": true, "budget": budget }))
    } else {
        desk.board.update_task(pid, id, |t| {
            let tr = t.budget_track.get_or_insert_with(Track::default);
            tr.card = None;
            tr.raise = None;
        })?;
        super::engine::cancel_task(desk, pid, id).await?;
        desk.board.log(pid, id, "budget", "владелец остановил задачу по бюджету");
        super::session::curator_note(desk, pid, id, "владелец остановил задачу по бюджету", false).await;
        Ok(json!({ "ok": true, "stopped": true }))
    }
}

/// Ответ на карточку «Бюджет» из «Ждут решения» или push.
pub async fn decide_card(desk: &Arc<Desk>, card: &str, go_on: bool, by: &str) -> Option<DecideReply> {
    let a = desk.approvals.get(card)?;
    if a.state != ApprovalState::Pending {
        return Some(a.reply_of(true));
    }
    let task = super::session::task_of_key(a.task_key.as_deref())?.to_string();
    if let Err(e) = resolve(desk, &a.project_id, &task, go_on, by).await {
        tracing::warn!("бюджет {card}: {e:#}");
        let _ = desk.approvals.resolve(card, ApprovalState::Expired, by);
    }
    desk.approvals.get(card).map(|a| a.reply_of(false))
}

// ---------- куратор ----------

/// Куратор меняет бюджет: снизить — всегда, поднять — в пределах `curatorMayRaiseBudget`.
pub fn curator_set(desk: &Arc<Desk>, pid: &str, id: &str, new: f64, why: &str) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    let cfg = get_cfg(desk, pid);
    let (ok, msg) = curator_allows(&cfg, t.budget, t.budget_track.as_ref(), new);
    if !ok {
        anyhow::bail!("{msg}");
    }
    let raised = t.budget.is_some_and(|b| new > b);
    let paused = t.frozen && t.budget_track.as_ref().is_some_and(|tr| tr.paused_at.is_some() && tr.card.is_some());
    desk.board.update_task(pid, id, |t| {
        let base = t.budget;
        t.budget = Some(new);
        let tr = t.budget_track.get_or_insert_with(Track::default);
        if tr.base.is_none() {
            tr.base = base.or(Some(new));
        }
        if raised {
            tr.curator_raises += 1;
        }
    })?;
    desk.board.log(pid, id, "budget", &format!("куратор: бюджет {}{}", usd(new), if why.is_empty() { String::new() } else { format!(" — {why}") }));
    super::session::changed(desk, pid);
    Ok(json!({ "ok": true, "budget": new, "pausedByBudget": paused, "hint": if paused { "задача стоит по бюджету: продолжить её может владелец кнопкой в карточке" } else { "" } }))
}

/// Можно ли куратору поставить бюджет `new` (и почему нет).
pub fn curator_allows(cfg: &BudgetCfg, cur: Option<f64>, track: Option<&Track>, new: f64) -> (bool, String) {
    if !new.is_finite() || new <= 0.0 {
        return (false, "budget — сумма в $ больше нуля".into());
    }
    let Some(cur) = cur else { return (true, String::new()) };
    if new <= cur {
        return (true, String::new());
    }
    let tr = track.cloned().unwrap_or_default();
    let base = tr.base.unwrap_or(cur);
    let cap = base * (1.0 + cfg.curator_raise_pct / 100.0);
    if cfg.curator_raise_pct <= 0.0 || tr.curator_raises >= cfg.curator_raise_times {
        return (false, format!("поднять бюджет выше {} может только владелец: спроси его в чате (сколько и зачем)", usd(cur)));
    }
    if new > cap + 1e-9 {
        return (false, format!("сам можешь поднять бюджет не выше {} (+{}% от исходного {}); больше — спроси владельца", usd(cap), cfg.curator_raise_pct, usd(base)));
    }
    (true, String::new())
}

/// Куратор хочет разморозить задачу, стоящую по бюджету, — нельзя.
pub fn guard_unfreeze(desk: &Desk, pid: &str, id: &str) -> anyhow::Result<()> {
    let t = desk.board.task(pid, id)?;
    let by_budget = t.frozen && t.budget_track.as_ref().is_some_and(|tr| tr.card.is_some());
    if by_budget {
        anyhow::bail!("The task is stopped by budget: only the owner can resume it (the «Бюджет» card); raise the budget with set_budget within the setting or ask the owner");
    }
    Ok(())
}

pub fn curator_tools() -> Vec<Value> {
    vec![json!({
        "name": "set_budget",
        "description": "Set a task budget in $: lower freely, raise within the project limit (default once, +50 %); more — ask the owner.",
        "inputSchema": { "type": "object", "properties": { "task_id": { "type": "string" }, "budget": { "type": "number", "description": "new budget, $" }, "why": { "type": "string" } }, "required": ["task_id", "budget"] }
    })]
}

/// Аргументы `create_task`: бюджет и размер.
pub fn parse_args(a: &Value) -> (Option<f64>, Option<String>) {
    (money(a.get("budget")), a.get("size").and_then(Value::as_str).and_then(parse_size))
}

pub fn parse_size(s: &str) -> Option<String> {
    let s = s.trim().to_uppercase();
    let s = s.trim_matches(|c: char| !c.is_alphanumeric());
    match s {
        "S" | "M" | "L" => Some(s.to_string()),
        "МАЛЕНЬКАЯ" | "МАЛЫЙ" => Some("S".into()),
        "СРЕДНЯЯ" | "СРЕДНИЙ" => Some("M".into()),
        "БОЛЬШАЯ" | "БОЛЬШОЙ" => Some("L".into()),
        _ => None,
    }
}

/// Строка «РАЗМЕР: M» в ответе агента (последняя).
pub fn size_in_report(report: &str) -> Option<String> {
    report.lines().rev().find_map(|l| {
        let l = l.trim().trim_start_matches(['*', '-', ' ']);
        let up = l.to_uppercase();
        let rest = up.strip_prefix("РАЗМЕР").or_else(|| up.strip_prefix("SIZE"))?;
        parse_size(rest.trim_start_matches([':', ' ', '*']).split_whitespace().next()?)
    })
}

// ---------- фазы ----------

/// Заметка в сообщение фазы: на Planning — просьба оценить размер, после `warnPct` — остаток бюджета,
/// всегда — строка времени и денег ([`Pace`]).
pub fn phase_note(desk: &Desk, pid: &str, id: &str, phase: &str) -> Option<String> {
    let t = desk.board.task(pid, id).ok()?;
    let mut parts = Vec::new();
    if phase == "planning" {
        parts.push(format!("At the end of the plan estimate the scope in one line, literally «РАЗМЕР: S», «РАЗМЕР: M» or «РАЗМЕР: L» {}.", crate::ext::SIZE_HINT));
    }
    if let Some(n) = t.budget_track.as_ref().and_then(|tr| tr.agent_note.clone()) {
        let _ = desk.board.update_task(pid, id, |t| {
            if let Some(tr) = t.budget_track.as_mut() {
                tr.agent_note = None;
            }
        });
        parts.push(n);
    }
    // Время и деньги — в каждое сообщение фазы, при возврате и после перезапуска (не в системный промпт: кэш).
    if let Some(p) = pace(desk, pid, id) {
        parts.push(p.text());
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// Что агенту видно о времени и деньгах задачи (строка [`pace_line`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pace {
    /// Минут с первого запуска фазы.
    pub elapsed_min: i64,
    pub spent: f64,
    pub budget: Option<f64>,
    /// Оценка стоимости по истории ([`estimate`]) и откуда она.
    pub estimate: Option<(f64, String)>,
    pub size: Option<String>,
}

impl Pace {
    /// «Быстро»: маленькая задача или потрачено от 80% бюджета или оценки; иначе — не спешить.
    pub fn quick(&self) -> bool {
        let near = |limit: Option<f64>| limit.is_some_and(|l| l > 0.0 && self.spent >= 0.8 * l);
        self.size.as_deref() == Some("S") || near(self.budget) || near(self.estimate.as_ref().map(|e| e.0))
    }

    /// Одна строка с настоящими числами: сколько прошло, потрачено, бюджет и оценка, если есть, и темп.
    pub fn text(&self) -> String {
        let time = match self.elapsed_min {
            m if m < 60 => format!("{} min", m.max(0)),
            m => format!("{} h {:02} min", m / 60, m % 60),
        };
        let mut s = format!("Time and budget: {time} on the task, spent {}", usd(self.spent));
        if let Some(b) = self.budget {
            s.push_str(&format!(" of the {} budget (the panel pauses the task at the limit)", usd(b)));
        }
        if let Some((e, from)) = &self.estimate {
            s.push_str(&format!("; estimate ~{} ({from})", usd(*e)));
        }
        if let Some(sz) = &self.size {
            s.push_str(&format!("; size {sz}"));
        }
        s.push_str(if self.quick() {
            ". Pace: finish quickly — the essentials first, no extras."
        } else {
            ". Pace: no rush — use the time and tools the work needs."
        });
        s
    }
}

/// [`Pace`] задачи: время — от первого запуска фазы (иначе от создания), расход — метрики,
/// оценка — средняя по истории для размера и модели задачи.
pub fn pace(desk: &Desk, pid: &str, id: &str) -> Option<Pace> {
    let t = desk.board.task(pid, id).ok()?;
    let start = t.history.iter().find(|h| h.kind == "phase").map(|h| h.at.as_str()).unwrap_or(&t.created_at);
    let start = chrono::DateTime::parse_from_rfc3339(start).ok()?;
    let elapsed_min = (chrono::Utc::now() - start.with_timezone(&chrono::Utc)).num_minutes();
    let model = t.sdk_model.clone().or(t.launched_model.clone());
    let estimate = t.size.as_deref().and_then(|sz| estimate(desk, pid, Some(sz), model.as_deref()));
    Some(Pace { elapsed_min, spent: desk.board.metrics.task_spent(pid, id), budget: t.budget, estimate, size: t.size.clone() })
}

/// Итог Planning: размер из строки «РАЗМЕР: …».
pub fn on_planning_report(desk: &Desk, pid: &str, id: &str, report: &str) {
    if let Some(size) = size_in_report(report) {
        let _ = desk.board.update_task(pid, id, |t| t.size = Some(size.clone()));
        desk.board.metrics.set_size(pid, id, &size);
    }
}

/// Оценка стоимости по истории: средняя законченных задач этого размера на этой модели, иначе этого
/// размера на всех моделях, иначе средняя задачи на модели (`model_stats`).
pub fn estimate(desk: &Desk, pid: &str, size: Option<&str>, model: Option<&str>) -> Option<(f64, String)> {
    let since = crate::util::now_millis() - 90 * super::metrics::DAY_MS;
    let sizes = desk.board.metrics.size_stats(pid, since);
    let models = desk.board.metrics.model_stats(pid, since);
    estimate_from(&sizes, &models, size, model)
}

pub fn estimate_from(sizes: &[super::metrics::SizeStat], models: &[super::metrics::ModelStat], size: Option<&str>, model: Option<&str>) -> Option<(f64, String)> {
    let model = model.filter(|m| !m.is_empty());
    if let Some(sz) = size {
        if let Some(m) = model {
            if let Some(r) = sizes.iter().find(|r| r.size == sz && r.model == m) {
                return Some((r.avg_cost, format!("средняя {sz}-задачи на {m} ({} задач)", r.tasks)));
            }
        }
        if let Some(r) = sizes.iter().find(|r| r.size == sz && r.model.is_empty()) {
            return Some((r.avg_cost, format!("средняя {sz}-задачи ({} задач)", r.tasks)));
        }
    }
    let m = model?;
    let r = models.iter().find(|r| r.kind.is_none() && r.model == m && r.finished > 0)?;
    Some((r.avg_cost, format!("средняя задача на {m} ({} задач)", r.tasks)))
}

// ---------- карточки доски ----------

/// Потрачено задачами доски: сумма цен ходов, как `tokens.cost` свёртки (итоги копятся в метриках).
pub fn spent_map(desk: &Desk, pid: &str, b: &super::store::BoardFile) -> std::collections::HashMap<String, f64> {
    if b.tasks.is_empty() {
        return Default::default();
    }
    desk.board.metrics.spent_by_task(pid)
}

/// Траты и бюджет на карточке: `spent` (если что-то потрачено или есть бюджет), `budget`, `budgetPaused`, `size`.
pub fn annotate(tv: &mut Value, t: &Task, spent: &std::collections::HashMap<String, f64>) {
    tv["size"] = json!(t.size);
    let s = spent.get(&t.id).copied().unwrap_or(0.0);
    if s > 0.0 {
        tv["spent"] = json!(s);
    }
    if let Some(b) = t.budget {
        tv["budget"] = json!(b);
        tv["spent"] = json!(s);
        tv["budgetPaused"] = json!(t.frozen && t.budget_track.as_ref().is_some_and(|tr| tr.card.is_some()));
    }
}

// ---------- HTTP ----------

fn view(desk: &Desk, pid: &str, t: &Task) -> Value {
    let stats = desk.board.metrics.task_stats(pid, &t.id);
    let cfg = get_cfg(desk, pid);
    let cost = desk.board.metrics.cost();
    let model = t.failover_model.clone().or_else(|| t.launched_model.clone()).or_else(|| stats.model.clone());
    let est = estimate(desk, pid, t.size.as_deref(), model.as_deref());
    let tr = t.budget_track.clone().unwrap_or_default();
    json!({
        "id": t.id,
        "budget": t.budget,
        "size": t.size,
        "spent": stats.tokens.cost,
        "exact": stats.tokens.exact,
        "unpriced": stats.tokens.unpriced,
        "turns": stats.tokens.turns,
        "exactTurns": stats.tokens.exact_turns,
        "breakdown": breakdown(&stats.spend),
        "warnPct": cfg.warn_pct,
        "pausePct": cfg.pause_pct,
        "paused": t.frozen && tr.card.is_some(),
        "raise": tr.raise,
        "estimate": est.as_ref().map(|e| e.0),
        "estimateWhy": est.map(|e| e.1),
        "usdRub": cost.rate(),
        "defaultBudget": cfg.default_task,
    })
}

/// Разбивка трат задачи: этап, модель, ходы, $ (по убыванию стоимости, как в свёртке).
pub fn breakdown(rows: &[super::metrics::PhaseModel]) -> Vec<Value> {
    rows.iter()
        .map(|p| json!({ "phase": p.phase, "model": p.model, "turns": p.tok.turns, "cost": p.tok.cost, "exact": p.tok.exact, "unpriced": p.tok.unpriced }))
        .collect()
}

/// Чаты владельца о задаче (ключ страницы задач `agtx:<id>`, «Сделать с Claude»): их траты — по
/// транскриптам (`task_cost.rs`), отдельно от `spent` агентов (бюджет считает только агентов).
pub async fn with_chats(desk: &Desk, pid: &str, id: &str, v: &mut Value) {
    let (rows, _) = crate::task_cost::chats_of(desk, Some(pid), &crate::work_tasks::board_key(id)).await;
    if rows.is_empty() {
        return;
    }
    v["chatSpent"] = json!(rows.iter().map(|r| r.tok.cost).sum::<f64>());
    v["chatTurns"] = json!(rows.iter().map(|r| r.tok.turns).sum::<u64>());
    v["chatUnpriced"] = json!(rows.iter().map(|r| r.tok.unpriced).sum::<u64>());
    let mut all: Vec<Value> = v["breakdown"].as_array().cloned().unwrap_or_default();
    all.extend(rows.iter().map(crate::task_cost::row_json));
    all.sort_by(|a, b| b["cost"].as_f64().unwrap_or(0.0).total_cmp(&a["cost"].as_f64().unwrap_or(0.0)).then(b["turns"].as_u64().cmp(&a["turns"].as_u64())));
    v["breakdown"] = json!(all);
}

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(400, format!("{e}"))
}

/// `GET /api/p/:pid/board/tasks/:id/budget`
async fn route_get(State(desk): State<AppState>, AxPath((pid, id)): AxPath<(String, String)>) -> Result<Response, ApiError> {
    let t = desk.board.task(&pid, &id).map_err(bad)?;
    let mut v = view(&desk, &pid, &t);
    with_chats(&desk, &pid, &t.id, &mut v).await;
    Ok(Json(v).into_response())
}

#[derive(Deserialize)]
struct SetBody {
    /// `null` — без бюджета.
    budget: Option<Value>,
    size: Option<String>,
}

/// `POST /api/p/:pid/board/tasks/:id/budget {budget, size}` — владелец задаёт бюджет и размер.
async fn route_set(State(desk): State<AppState>, AxPath((pid, id)): AxPath<(String, String)>, bytes: Bytes) -> Result<Response, ApiError> {
    let raw: Value = serde_json::from_slice(&bytes).map_err(bad)?;
    let b: SetBody = serde_json::from_value(raw.clone()).map_err(bad)?;
    let t = desk.board.task(&pid, &id).map_err(bad)?;
    let budget = if raw.get("budget").is_some() { b.budget.as_ref().and_then(|v| money(Some(v))) } else { t.budget };
    let size = match b.size.as_deref() {
        Some("") => None,
        Some(s) => Some(parse_size(s).ok_or_else(|| ApiError::new(400, "size: S, M или L"))?),
        None => t.size.clone(),
    };
    desk.board
        .update_task(&pid, &id, |t| {
            t.budget = budget;
            t.size = size.clone();
            let tr = t.budget_track.get_or_insert_with(Track::default);
            tr.base = budget;
            tr.curator_raises = 0;
        })
        .map_err(bad)?;
    if size.is_some() && size != t.size {
        desk.board.metrics.set_size(&pid, &id, size.as_deref().unwrap_or(""));
    }
    if budget != t.budget {
        desk.board.log(&pid, &id, "budget", &match budget {
            Some(b) => format!("владелец: бюджет {}", usd(b)),
            None => "владелец: без бюджета".into(),
        });
    }
    super::session::changed(&desk, &pid);
    let t = desk.board.task(&pid, &id).map_err(bad)?;
    let mut v = view(&desk, &pid, &t);
    with_chats(&desk, &pid, &t.id, &mut v).await;
    Ok(Json(v).into_response())
}

/// `POST /api/p/:pid/board/tasks/:id/budget/decide {continue: bool}` — кнопки на странице задачи.
async fn route_decide(State(desk): State<AppState>, AxPath((pid, id)): AxPath<(String, String)>, bytes: Bytes) -> Result<Response, ApiError> {
    let v: Value = serde_json::from_slice(&bytes).map_err(bad)?;
    let go_on = v.get("continue").and_then(Value::as_bool).unwrap_or(false);
    let r = resolve(&desk, &pid, &id, go_on, "ui").await.map_err(bad)?;
    Ok(Json(r).into_response())
}

/// `GET /api/p/:pid/board/budget/estimate?size=M&model=…` — оценка для формы новой задачи.
async fn route_estimate(State(desk): State<AppState>, AxPath(pid): AxPath<String>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    let est = estimate(&desk, &pid, q.get("size").map(String::as_str), q.get("model").map(String::as_str));
    let cfg = get_cfg(&desk, &pid);
    Json(json!({ "estimate": est.as_ref().map(|e| e.0), "why": est.map(|e| e.1), "defaultBudget": cfg.default_task, "usdRub": desk.board.metrics.cost().rate() })).into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/tasks/{id}/budget", get(route_get).post(route_set))
        .route("/api/p/{pid}/board/tasks/{id}/budget/decide", post(route_decide))
        .route("/api/p/{pid}/board/budget/estimate", get(route_estimate))
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
