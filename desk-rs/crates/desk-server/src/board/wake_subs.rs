//! Подписки и будильники куратора: чего он ждёт, решает он сам, а не каждое событие доски.
//!
//! - `wake_on`: задача #N перешла в статус X или в Done, любой отчёт #N, любое событие #N, все задачи
//!   пункта плана в Done. Совпавшее событие будит куратора, даже информационное (`wake.rs`), и
//!   подписка снимается. Пункт в `waiting` (или отданный задачам «#N ●») подписан неявно: последняя
//!   готовая задача пункта будит куратора.
//! - `wake_at`: ход в назначенное время с причиной — один раз или с повтором (`every` минут,
//!   `daily` «ЧЧ:ММ», по будням). Хранятся в памяти куратора (`curator-memory.json`), поэтому переживают
//!   перезапуск панели; пауза и стоп их не теряют: после снятия срабатывает один догоняющий раз.
//!   Повтор, наступивший во время хода куратора, пропускается.
//!
//! Подписки и будильники видны в `get_state` куратора и снимаются по номеру.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::Desk;

use super::memory::{self, Agent};
use super::wake::Wake;
use super::{store, Caller, Role};

/// Повтор будильника не чаще — для частых проверок есть `wake_on` и `ci_run`.
pub const MIN_REPEAT_MIN: u32 = 30;
/// `every` без `until` и `times` — сутки.
const EVERY_DEFAULT_HOURS: i64 = 24;
/// Сколько подписок и будильников держит куратор.
const MAX_ITEMS: usize = 30;
/// Проверка будильников (`run_loop`).
const EVERY: Duration = Duration::from_secs(20);

/// Подписка куратора.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sub {
    pub id: u32,
    /// Номер задачи (#N); `None` — подписка на пункт плана.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<u64>,
    /// `done` | `report` | `any` | `status:<статус>`; у пункта — `done`.
    pub on: String,
    /// Пункт плана: все его задачи в Done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub at: String,
}

impl Sub {
    pub fn label(&self) -> String {
        let what = match (self.task, self.step) {
            (Some(n), _) => match self.on.as_str() {
                "done" => format!("#{n} → Done"),
                "report" => format!("#{n}: отчёт"),
                "any" => format!("#{n}: любое событие"),
                s => format!("#{n} → {}", s.strip_prefix("status:").unwrap_or(s)),
            },
            (None, Some(s)) => format!("пункт {s}: все задачи в Done"),
            (None, None) => "?".into(),
        };
        format!("[{}] {what}{}", self.id, self.why.as_deref().map(|w| format!(" — {w}")).unwrap_or_default())
    }
}

/// Будильник куратора.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Alarm {
    pub id: u32,
    /// Ближайшее срабатывание (RFC3339, UTC).
    pub next: String,
    pub reason: String,
    pub set_at: String,
    /// Повтор каждые N минут.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<u32>,
    /// Повтор каждый день в «ЧЧ:ММ» (местное время панели).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily: Option<String>,
    /// `daily` только по будням.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub weekdays: bool,
    /// Повтор до (RFC3339, UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// Повтор не больше N раз.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub times: Option<u32>,
    /// Сколько раз сработал.
    pub fired: u32,
}

fn parse_utc(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

fn fmt_utc(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_hm(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

/// Ближайшее «ЧЧ:ММ» строго после `after` (в его часовом поясе); `weekdays` — пропуская субботу и воскресенье.
pub fn next_daily<Tz: TimeZone>(hm: NaiveTime, weekdays: bool, after: &DateTime<Tz>) -> Option<DateTime<Utc>> {
    let tz = after.timezone();
    let mut day = after.date_naive();
    for _ in 0..10 {
        let weekend = matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
        if !(weekdays && weekend) {
            if let Some(t) = tz.from_local_datetime(&day.and_time(hm)).earliest() {
                if t > *after {
                    return Some(t.with_timezone(&Utc));
                }
            }
        }
        day = day.succ_opt()?;
    }
    None
}

/// Время будильника: RFC3339, «ГГГГ-ММ-ДД ЧЧ:ММ» или «ЧЧ:ММ» (ближайшее такое), в поясе `now`.
pub fn parse_at<Tz: TimeZone>(s: &str, now: &DateTime<Tz>) -> anyhow::Result<DateTime<Utc>> {
    let s = s.trim();
    if let Some(t) = parse_utc(s) {
        return Ok(t);
    }
    let tz = now.timezone();
    for f in ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return tz.from_local_datetime(&n).earliest().map(|t| t.with_timezone(&Utc)).ok_or_else(|| anyhow!("time {s} does not exist in the panel's time zone"));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return tz.from_local_datetime(&d.and_time(NaiveTime::MIN)).earliest().map(|t| t.with_timezone(&Utc)).ok_or_else(|| anyhow!("bad date {s}"));
    }
    if let Some(hm) = parse_hm(s) {
        return next_daily(hm, false, now).ok_or_else(|| anyhow!("bad time {s}"));
    }
    bail!("at: RFC3339, \"YYYY-MM-DD HH:MM\" or \"HH:MM\" (panel local time); got «{}»", store::clip(s, 60))
}

impl Alarm {
    pub fn recurring(&self) -> bool {
        self.every.is_some() || self.daily.is_some()
    }

    /// Следующее срабатывание строго после `now` (пропущенные во время паузы — не догоняются);
    /// `None` — повтора нет или он кончился (`until`, `times`).
    pub fn next_after<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<DateTime<Utc>> {
        if self.times.is_some_and(|n| self.fired >= n) {
            return None;
        }
        let now_utc = now.with_timezone(&Utc);
        let t = if let Some(every) = self.every {
            let step = chrono::Duration::minutes(i64::from(every.max(1)));
            let mut t = parse_utc(&self.next)?;
            if t <= now_utc {
                let k = (now_utc - t).num_seconds() / step.num_seconds() + 1;
                t += step * k as i32;
            }
            t
        } else if let Some(d) = &self.daily {
            next_daily(parse_hm(d)?, self.weekdays, now)?
        } else {
            return None;
        };
        if self.until.as_deref().and_then(parse_utc).is_some_and(|u| t > u) {
            return None;
        }
        Some(t)
    }

    pub fn label(&self) -> String {
        let next = parse_utc(&self.next).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| self.next.clone());
        let mut rep = Vec::new();
        if let Some(e) = self.every {
            rep.push(format!("каждые {e} мин"));
        }
        if let Some(d) = &self.daily {
            rep.push(format!("каждый {} в {d}", if self.weekdays { "будний день" } else { "день" }));
        }
        if let Some(u) = self.until.as_deref().and_then(parse_utc) {
            rep.push(format!("до {}", u.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")));
        }
        if let Some(n) = self.times {
            rep.push(format!("{} из {n} раз", self.fired));
        }
        let rep = if rep.is_empty() { String::new() } else { format!(" ({})", rep.join(", ")) };
        format!("[{}] {next}{rep}: {}", self.id, self.reason)
    }
}

/// Что вышло с попыткой разбудить куратора будильниками.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// Ход ушёл.
    Fired,
    /// Идёт ход куратора: повтор пропускается, разовый ждёт конца хода.
    Busy,
    /// Пауза, стоп, предел, модель недоступна: всё остаётся, после снятия — один догоняющий раз.
    Blocked,
}

/// Будильники, срок которых пришёл.
pub fn due(alarms: &[Alarm], now: DateTime<Utc>) -> Vec<u32> {
    alarms.iter().filter(|a| parse_utc(&a.next).is_none_or(|t| t <= now)).map(|a| a.id).collect()
}

/// После попытки: сработавшие разовые снимаются, повторы переходят на следующий срок (кончившиеся
/// снимаются); пропущенный во время хода повтор — тоже на следующий срок.
pub fn settle<Tz: TimeZone>(alarms: &mut Vec<Alarm>, due: &[u32], how: Attempt, now: &DateTime<Tz>) {
    if how == Attempt::Blocked {
        return;
    }
    alarms.retain_mut(|a| {
        if !due.contains(&a.id) {
            return true;
        }
        if !a.recurring() {
            return how == Attempt::Busy;
        }
        if how == Attempt::Fired {
            a.fired += 1;
        }
        match a.next_after(now) {
            Some(t) => {
                a.next = fmt_utc(t);
                true
            }
            None => false,
        }
    });
}

/// Аргументы `wake_at` → будильник (без номера).
pub fn alarm_from_args<Tz: TimeZone>(a: &Value, now: &DateTime<Tz>) -> anyhow::Result<Alarm> {
    let reason = a.get("reason").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()).ok_or_else(|| anyhow!("reason is required: what to do when the alarm goes off"))?;
    let now_utc = now.with_timezone(&Utc);
    let every = match a.get("every") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_f64().filter(|m| m.is_finite() && *m > 0.0).ok_or_else(|| anyhow!("every: minutes, a number"))?),
    };
    let daily = a.get("daily").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if every.is_some() && daily.is_some() {
        bail!("every or daily, not both");
    }
    if let Some(m) = every {
        if m < f64::from(MIN_REPEAT_MIN) {
            bail!("every: at least {MIN_REPEAT_MIN} minutes. To react to a task event use wake_on (task: #N, on: done | report | <status>); to wait for a CI run use plan_step(id, waiting, ci_run: URL) — the panel watches it.");
        }
    }
    let daily_hm = daily.map(|d| parse_hm(d).ok_or_else(|| anyhow!("daily: \"HH:MM\" (panel local time); got «{d}»"))).transpose()?;
    let in_minutes = a.get("in_minutes").and_then(Value::as_f64).filter(|m| m.is_finite() && *m >= 0.0);
    let at = a.get("at").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let first = match (at, in_minutes) {
        (Some(at), _) => Some(parse_at(at, now)?),
        (None, Some(m)) => Some(now_utc + chrono::Duration::milliseconds((m * 60_000.0) as i64)),
        (None, None) => None,
    };
    let until = a.get("until").and_then(Value::as_str).map(|u| parse_at(u, now)).transpose()?;
    let times = a.get("times").and_then(Value::as_u64).map(|n| n.clamp(1, 10_000) as u32);
    let weekdays = a.get("weekdays").and_then(Value::as_bool).unwrap_or(false);
    let mut alarm = Alarm { reason: store::clip(reason, 500), set_at: fmt_utc(now_utc), weekdays: weekdays && daily_hm.is_some(), times, until: until.map(fmt_utc), ..Default::default() };
    let next = if let Some(m) = every {
        alarm.every = Some(m.round() as u32);
        if alarm.until.is_none() && alarm.times.is_none() {
            alarm.until = Some(fmt_utc(now_utc + chrono::Duration::hours(EVERY_DEFAULT_HOURS)));
        }
        first.unwrap_or(now_utc + chrono::Duration::minutes(i64::from(alarm.every.unwrap_or(MIN_REPEAT_MIN))))
    } else if let Some(hm) = daily_hm {
        alarm.daily = daily.map(String::from);
        match first {
            Some(t) => t,
            None => next_daily(hm, alarm.weekdays, now).ok_or_else(|| anyhow!("daily: no such time"))?,
        }
    } else {
        first.ok_or_else(|| anyhow!("when: at (time) or in_minutes; to repeat — every (minutes) or daily (\"HH:MM\")"))?
    };
    if alarm.until.as_deref().and_then(parse_utc).is_some_and(|u| u < next) {
        bail!("until is before the first alarm");
    }
    alarm.next = fmt_utc(next);
    Ok(alarm)
}

// ---------- подписки: совпадение ----------

/// Событие задачи для подписок.
#[derive(Debug, Clone, Copy)]
pub struct TaskEvent<'a> {
    pub number: u64,
    pub status: &'a str,
    pub kind: Wake,
}

fn sub_matches(s: &Sub, ev: &TaskEvent) -> bool {
    s.task == Some(ev.number)
        && match s.on.as_str() {
            "any" => true,
            "report" => ev.kind == Wake::Report,
            "done" => ev.status == "done",
            on => on.strip_prefix("status:") == Some(ev.status),
        }
}

/// Номера подписок на задачи, совпавших с событием.
pub fn task_hits(subs: &[Sub], ev: &TaskEvent) -> Vec<u32> {
    subs.iter().filter(|s| sub_matches(s, ev)).map(|s| s.id).collect()
}

fn ref_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"#(\d{1,4})\s*([✓●○⏸✗])").unwrap())
}

fn num_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"#(\d{1,4})").unwrap())
}

/// Все задачи пункта готовы: пункт сделан (в том числе панелью — `sync_refs`) или все его «#N» — ✓/✗.
/// `None` — пункта нет ни в плане, ни в «Сделано».
pub fn step_done(plan: &memory::Plan, id: u32) -> Option<bool> {
    if let Some(s) = plan.steps.iter().find(|s| s.id == id) {
        let marks: Vec<String> = ref_re().captures_iter(&s.text).map(|c| c[2].to_string()).collect();
        return Some(s.status == "done" || (!marks.is_empty() && marks.iter().all(|m| m == "✓" || m == "✗")));
    }
    plan.archive.iter().find(|s| s.id == id).map(|s| s.status == "done")
}

/// Пункты, подписанные неявно: ждут (`waiting` или отданы задачам «#N ●») и ссылаются на задачи.
pub fn implicit_steps(plan: &memory::Plan) -> Vec<u32> {
    plan.steps
        .iter()
        .filter(|s| matches!(s.status.as_str(), "waiting" | "doing" | "todo"))
        .filter(|s| s.waiting() || super::autopilot::delegated(s))
        .filter(|s| ref_re().is_match(&s.text))
        .map(|s| s.id)
        .collect()
}

/// Пункт закрыт событием: был в `before` (неявная подписка) и теперь все его задачи готовы.
pub fn implicit_hits(before: &[u32], plan: &memory::Plan) -> Vec<u32> {
    before.iter().copied().filter(|id| step_done(plan, *id) == Some(true)).collect()
}

/// Подписки на пункты: (сработавшие, пропавшие пункты — снять молча).
pub fn step_hits(subs: &[Sub], plan: &memory::Plan) -> (Vec<u32>, Vec<u32>) {
    let mut hit = Vec::new();
    let mut gone = Vec::new();
    for s in subs.iter().filter(|s| s.task.is_none()) {
        match s.step.and_then(|id| step_done(plan, id)) {
            Some(true) => hit.push(s.id),
            Some(false) => {}
            None => gone.push(s.id),
        }
    }
    (hit, gone)
}

/// Пункт под присмотром: на него или его задачи есть подписка, или стоит будильник — запасная
/// проверка (`autopilot::stall_reason`) его не считает застоем.
pub fn covers(auto: &super::autopilot::AutoState, step: &memory::Step) -> bool {
    if !auto.alarms.is_empty() {
        return true;
    }
    let text = format!("{} {}", step.text, step.note.as_deref().unwrap_or(""));
    let nums: Vec<u64> = num_re().captures_iter(&text).filter_map(|c| c[1].parse().ok()).collect();
    auto.subs.iter().any(|s| s.step == Some(step.id) || s.task.is_some_and(|n| nums.contains(&n)))
}

/// Событие задачи `task_id` (после `memory::board_event`): сработавшие подписки снимаются.
/// `before` — неявно подписанные пункты до события. Возвращает подписи сработавшего (пусто — нет).
pub fn on_task_event(desk: &Desk, pid: &str, task_id: &str, kind: Wake, before: &[u32]) -> Vec<String> {
    if !desk.config().board.memory.enabled {
        return vec![];
    }
    let Ok(t) = desk.board.task(pid, task_id) else { return vec![] };
    let ev = TaskEvent { number: t.number, status: &t.status, kind };
    desk.board.memory.update(pid, &Agent::Curator, |m| {
        let mut labels: Vec<String> = implicit_hits(before, &m.plan).into_iter().map(|id| format!("пункт {id}: все задачи готовы")).collect();
        let mut fired = task_hits(&m.auto.subs, &ev);
        let (steps, gone) = step_hits(&m.auto.subs, &m.plan);
        fired.extend(steps);
        labels.extend(m.auto.subs.iter().filter(|s| fired.contains(&s.id)).map(|s| format!("wake_on {}", s.label())));
        m.auto.subs.retain(|s| !fired.contains(&s.id) && !gone.contains(&s.id));
        labels
    })
}

// ---------- будильники: срабатывание ----------

fn ticking() -> &'static Mutex<HashSet<String>> {
    static T: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Будильники проекта, срок которых пришёл: разбудить куратора одним ходом.
pub async fn tick(desk: &Arc<Desk>, pid: &str) {
    let key = format!("{}#{pid}", desk.paths.data_dir.display());
    if !ticking().lock().unwrap().insert(key.clone()) {
        return;
    }
    tick_inner(desk, pid).await;
    ticking().lock().unwrap().remove(&key);
}

async fn tick_inner(desk: &Arc<Desk>, pid: &str) {
    let m = desk.board.memory.get(pid, &Agent::Curator);
    let ids = due(&m.auto.alarms, Utc::now());
    if ids.is_empty() {
        return;
    }
    // Куратор не запущен (перезапуск панели) — поднять его, если разговор был и будить можно.
    let cur = desk.board.get(pid).curator.clone();
    if super::session::alive(desk, cur.session_id.as_deref()).is_none() && cur.sdk_session_id.is_some() && super::autopilot::wants_forced(desk, pid) {
        let _ = super::session::ensure_curator(desk, pid, None).await;
    }
    let reasons: Vec<String> = m.auto.alarms.iter().filter(|a| ids.contains(&a.id)).map(|a| format!("- {}", a.label())).collect();
    let how = match super::autopilot::alarm_wake(desk, pid, &reasons).await {
        Ok(_) => Attempt::Fired,
        Err(super::autopilot::Block::Wait(r)) if r == super::autopilot::TURN_RUNNING => Attempt::Busy,
        Err(_) => Attempt::Blocked,
    };
    if how != Attempt::Blocked {
        desk.board.memory.update(pid, &Agent::Curator, |m| settle(&mut m.auto.alarms, &ids, how, &chrono::Local::now()));
        super::session::changed(desk, pid);
    }
    // Следующий срок — своим таймером (не ждать общего цикла); не сработавшие сейчас ждут конца хода,
    // снятия паузы или общего цикла — иначе таймер крутился бы вхолостую.
    arm_next(desk, pid, false);
}

/// Проверить будильники сейчас (конец хода, снятие паузы).
pub fn kick_alarms(desk: &Arc<Desk>, pid: &str) {
    if desk.board.memory.with(pid, &Agent::Curator, |m| m.auto.alarms.is_empty()) {
        return;
    }
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { tick(&d, &p).await });
}

/// Таймер до ближайшего будильника (если он в пределах часа; дальние ловит `run_loop`).
/// `due_too` — и уже наступивший (только что поставленный: срок хранится с точностью до секунды).
fn arm_next(desk: &Arc<Desk>, pid: &str, due_too: bool) {
    let now = Utc::now();
    let next = desk.board.memory.with(pid, &Agent::Curator, |m| m.auto.alarms.iter().filter_map(|a| parse_utc(&a.next)).filter(|t| due_too || *t > now).min());
    let Some(at) = next else { return };
    let wait = (at - now).to_std().unwrap_or_default();
    if wait > Duration::from_secs(3600) {
        return;
    }
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(wait + Duration::from_millis(50)).await;
        tick(&d, &p).await;
    });
}

/// Проверка будильников всех проектов (с запуска панели: срок, пришедший пока панель стояла, —
/// сразу после старта).
pub async fn run_loop(desk: Arc<Desk>) {
    loop {
        let cfg = desk.config();
        let pids: Vec<String> = cfg.projects.iter().filter(|p| super::native(&cfg, &p.id)).map(|p| p.id.clone()).collect();
        drop(cfg);
        for pid in pids {
            tick(&desk, &pid).await;
        }
        tokio::time::sleep(EVERY).await;
    }
}

// ---------- инструменты куратора ----------

pub const TOOLS: [&str; 2] = ["wake_on", "wake_at"];

pub fn curator_tools() -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let n = |d: &str| json!({ "type": "number", "description": d });
    vec![
        json!({
            "name": "wake_on",
            "description": "Wake me when this happens (quiet board events otherwise wait for my next turn). Task: on done | report | any | a status (planning, running, review…); or step: all its tasks in Done. Fires once and is removed. No args — list; cancel: id.",
            "inputSchema": { "type": "object", "properties": {
                "task": s("task id or #N"), "on": s("done (default) | report | any | <status>"), "step": { "type": "integer", "description": "plan item id" },
                "why": s("what you will do then"), "cancel": { "type": "integer", "description": "subscription id to remove" }
            } }
        }),
        json!({
            "name": "wake_at",
            "description": "Alarm: a turn at a time with the reason (survives restarts and pauses). Once: at or in_minutes. Repeat: every (minutes, ≥30; ends by until or times, default 24 h) or daily \"HH:MM\" (weekdays: true — Mon–Fri; until cancelled). A repeat due during my turn is skipped. No args — list; cancel: id.",
            "inputSchema": { "type": "object", "properties": {
                "at": s("RFC3339, \"YYYY-MM-DD HH:MM\" or \"HH:MM\" (panel local time)"), "in_minutes": n("minutes from now"), "reason": s("what to do then"),
                "every": n("repeat every N minutes (≥30)"), "daily": s("repeat daily at \"HH:MM\""), "weekdays": { "type": "boolean", "description": "daily: Mon–Fri only" },
                "until": s("repeat until (time)"), "times": { "type": "integer", "description": "repeat at most N times" },
                "cancel": { "type": "integer", "description": "alarm id to remove" }
            } }
        }),
    ]
}

/// Подписки и будильники куратора — для `get_state` и ответа инструментов.
pub fn listing(auto: &super::autopilot::AutoState) -> Value {
    json!({
        "subscriptions": auto.subs.iter().map(Sub::label).collect::<Vec<_>>(),
        "alarms": auto.alarms.iter().map(Alarm::label).collect::<Vec<_>>(),
    })
}

pub async fn tool_call(desk: &Arc<Desk>, caller: &Caller, name: &str, a: &Value) -> Option<anyhow::Result<Value>> {
    if caller.role != Role::Curator || !TOOLS.contains(&name) {
        return None;
    }
    Some(match name {
        "wake_on" => wake_on(desk, &caller.project, a),
        _ => wake_at(desk, &caller.project, a),
    })
}

fn statuses() -> [&'static str; 5] {
    ["backlog", "planning", "running", "review", "done"]
}

fn wake_on(desk: &Arc<Desk>, pid: &str, a: &Value) -> anyhow::Result<Value> {
    let store = &desk.board.memory;
    if let Some(id) = a.get("cancel").and_then(Value::as_u64) {
        let removed = store.update(pid, &Agent::Curator, |m| {
            let n = m.auto.subs.len();
            m.auto.subs.retain(|s| u64::from(s.id) != id);
            n != m.auto.subs.len()
        });
        if !removed {
            bail!("No subscription [{id}]");
        }
        super::session::changed(desk, pid);
        return Ok(json!({ "ok": true, "removed": id, "wake": listing(&store.get(pid, &Agent::Curator).auto) }));
    }
    let task = a.get("task").and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string())));
    let step = a.get("step").and_then(Value::as_u64).map(|s| s as u32);
    let why = a.get("why").and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty()).map(|w| store::clip(w, 200));
    let mut sub = Sub { why, at: store::now(), ..Default::default() };
    match (task, step) {
        (None, None) => return Ok(json!({ "wake": listing(&store.get(pid, &Agent::Curator).auto) })),
        (Some(_), Some(_)) => bail!("task or step, not both"),
        (Some(t), None) => {
            let b = desk.board.get(pid);
            let t = b.resolve(&t).ok_or_else(|| anyhow!("No task {t}"))?;
            let on = a.get("on").and_then(Value::as_str).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| "done".into());
            sub.task = Some(t.number);
            sub.on = match on.as_str() {
                "done" | "report" | "any" => on,
                s if statuses().contains(&s) => format!("status:{s}"),
                s => bail!("on: done | report | any | {}; got «{s}»", statuses().join(" | ")),
            };
        }
        (None, Some(id)) => {
            let plan = store.get(pid, &Agent::Curator).plan;
            if !plan.steps.iter().any(|s| s.id == id && !matches!(s.status.as_str(), "done" | "dropped")) {
                bail!("No open plan item [{id}]");
            }
            sub.step = Some(id);
            sub.on = "done".into();
        }
    }
    let label = store.update(pid, &Agent::Curator, |m| {
        if m.auto.subs.len() >= MAX_ITEMS {
            return Err(anyhow!("Too many subscriptions ({MAX_ITEMS}): cancel some"));
        }
        m.auto.wake_seq += 1;
        sub.id = m.auto.wake_seq;
        let label = sub.label();
        m.auto.subs.push(sub);
        Ok(label)
    })?;
    super::session::changed(desk, pid);
    Ok(json!({ "ok": true, "added": label, "wake": listing(&store.get(pid, &Agent::Curator).auto) }))
}

fn wake_at(desk: &Arc<Desk>, pid: &str, a: &Value) -> anyhow::Result<Value> {
    let store = &desk.board.memory;
    if let Some(id) = a.get("cancel").and_then(Value::as_u64) {
        let removed = store.update(pid, &Agent::Curator, |m| {
            let n = m.auto.alarms.len();
            m.auto.alarms.retain(|s| u64::from(s.id) != id);
            n != m.auto.alarms.len()
        });
        if !removed {
            bail!("No alarm [{id}]");
        }
        super::session::changed(desk, pid);
        return Ok(json!({ "ok": true, "removed": id, "wake": listing(&store.get(pid, &Agent::Curator).auto) }));
    }
    let asks = ["at", "in_minutes", "every", "daily", "reason"].iter().any(|k| a.get(*k).is_some_and(|v| !v.is_null()));
    if !asks {
        return Ok(json!({ "wake": listing(&store.get(pid, &Agent::Curator).auto) }));
    }
    let mut alarm = alarm_from_args(a, &chrono::Local::now())?;
    let label = store.update(pid, &Agent::Curator, |m| {
        if m.auto.alarms.len() >= MAX_ITEMS {
            return Err(anyhow!("Too many alarms ({MAX_ITEMS}): cancel some"));
        }
        m.auto.wake_seq += 1;
        alarm.id = m.auto.wake_seq;
        let label = alarm.label();
        m.auto.alarms.push(alarm);
        Ok(label)
    })?;
    super::session::changed(desk, pid);
    arm_next(desk, pid, true);
    Ok(json!({ "ok": true, "added": label, "wake": listing(&store.get(pid, &Agent::Curator).auto) }))
}

#[cfg(test)]
#[path = "wake_subs_tests.rs"]
mod tests;
