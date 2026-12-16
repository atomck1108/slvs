//! Активный режим куратора: пока в плане есть открытые пункты и модель доступна, куратор не ждёт
//! владельца — после хода панель сама будит его через `board.curator.autoContinueSeconds` (20 с)
//! сообщением «продолжай по плану» (с блоком плана, `memory.rs`), если есть пункт, по которому он
//! может продолжать сам (не `waiting` и не отданный идущим задачам «#N ●»).
//!
//! Иначе куратор спит до события доски, которое требует его (`wake.rs`: вопрос, разрешение, сбой,
//! возврат…), совпавшего с подпиской, или до своего будильника (`wake_subs.rs`) — оно будит его одним
//! сообщением (`event_wake`, `alarm_wake`). Запасной таймер
//! (`curatorWake.fallbackMinutes`, 10 мин) проверяет тишину: доска изменилась мимо заметок, задача
//! закончила фазу и ждёт куратора, а пункт ждёт агента, которого нет (и на него нет подписки или
//! будильника), — разбудить.
//!
//! Не будит: на паузе (владелец), ход спросил владельца или ждёт разрешения, все открытые пункты
//! ждут других (`waiting`), сработала защита от петли, модель недоступна (ждёт переключения или
//! сброса — не «стоп»). Пределы: `autoPerHour` пробуждений за час без сообщений владельца,
//! `dailyTurns` / `dailyTokens` за сутки, два хода подряд без продвижения (план, доска,
//! инструменты) — стоп с заметкой и одним уведомлением владельцу. Сообщение владельца сразу
//! перебивает ожидающее пробуждение и снимает стоп.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::claude_api::{OutgoingMessage, SessionState, SessionStatus};
use crate::Desk;

use super::memory::{self, Agent};
use super::store;

/// `board.curator`: активный режим.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoConfig {
    /// Пауза перед пробуждением; 0 — активный режим выключен.
    pub continue_secs: u64,
    pub per_hour: u32,
    pub daily_turns: u32,
    /// 0 — без предела.
    pub daily_tokens: u64,
    /// Ходов подряд без продвижения до стопа.
    pub no_progress_stop: u32,
}

impl Default for AutoConfig {
    fn default() -> Self {
        AutoConfig { continue_secs: 20, per_hour: 12, daily_turns: 150, daily_tokens: 0, no_progress_stop: 2 }
    }
}

impl AutoConfig {
    pub fn from_value(v: &Value) -> AutoConfig {
        let d = AutoConfig::default();
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        AutoConfig {
            continue_secs: n("autoContinueSeconds").map(|x| x.min(3600)).unwrap_or(d.continue_secs),
            per_hour: n("autoPerHour").map(|x| x.min(1000) as u32).unwrap_or(d.per_hour),
            daily_turns: n("dailyTurns").map(|x| x.min(100_000) as u32).unwrap_or(d.daily_turns),
            daily_tokens: n("dailyTokens").unwrap_or(d.daily_tokens),
            no_progress_stop: n("noProgressStop").map(|x| x.clamp(1, 100) as u32).unwrap_or(d.no_progress_stop),
        }
    }
}

/// Состояние активного режима (в памяти куратора, `curator-memory.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoState {
    /// Пауза куратора (владелец).
    pub paused: bool,
    /// Пробуждения после последнего сообщения владельца (время, для предела в час).
    pub wakes: Vec<String>,
    /// Сутки счёта (`YYYY-MM-DD`), ходов и токенов за них.
    pub day: String,
    pub day_turns: u32,
    pub day_tokens: u64,
    /// Ходов подряд без продвижения.
    pub no_progress: u32,
    /// Отпечаток плана и доски после прошлого хода.
    pub last_sig: String,
    /// Последний ход спросил владельца (вопрос в конце ответа).
    pub asked_owner: bool,
    /// Почему встал (стоп — до сообщения владельца); владельцу уведомлено один раз.
    pub stopped: Option<String>,
    /// Почему сейчас не будит (ожидание, не стоп).
    pub waiting: Option<String>,
    /// Подписки куратора на события задач и пунктов (`wake_on`, `wake_subs.rs`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subs: Vec<super::wake_subs::Sub>,
    /// Будильники куратора (`wake_at`): переживают перезапуск, паузу и стоп.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alarms: Vec<super::wake_subs::Alarm>,
    /// Последний выданный номер подписки или будильника.
    pub wake_seq: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// Подождать (модель недоступна, ход идёт, ждёт разрешения…): проверить позже.
    Wait(String),
    /// Встать до сообщения владельца (нет работы, предел, нет продвижения) — с уведомлением.
    Stop(String),
}

fn gens() -> &'static Mutex<HashMap<String, u64>> {
    static G: std::sync::OnceLock<Mutex<HashMap<String, u64>>> = std::sync::OnceLock::new();
    G.get_or_init(Default::default)
}

/// Поколение пробуждений проекта (своё у каждой панели: в тестах их много в одном процессе).
fn gen_key(desk: &Desk, pid: &str) -> String {
    format!("{}#{pid}", desk.paths.data_dir.display())
}

fn gen(desk: &Desk, pid: &str) -> u64 {
    *gens().lock().unwrap().get(&gen_key(desk, pid)).unwrap_or(&0)
}

fn bump(desk: &Desk, pid: &str) {
    *gens().lock().unwrap().entry(gen_key(desk, pid)).or_default() += 1;
}

/// Причина ожидания «идёт ход» (события ждут конца хода).
pub const TURN_RUNNING: &str = "идёт ход";

fn fb_gens() -> &'static Mutex<HashMap<String, u64>> {
    static G: std::sync::OnceLock<Mutex<HashMap<String, u64>>> = std::sync::OnceLock::new();
    G.get_or_init(Default::default)
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Отпечаток продвижения: план и колонки задач доски.
fn signature(desk: &Desk, pid: &str) -> String {
    let plan = desk.board.memory.get(pid, &Agent::Curator).plan;
    let steps: Vec<String> = plan.steps.iter().map(|s| format!("{}:{}:{}:{}", s.id, s.status, s.text, s.note.as_deref().unwrap_or(""))).collect();
    let b = desk.board.get(pid);
    let tasks: Vec<String> = b.tasks.iter().map(|t| format!("{}:{}:{}", t.id, t.status, t.phase_status.as_deref().unwrap_or(""))).collect();
    format!("{}|{}", steps.join(";"), tasks.join(";"))
}

/// Ответ кончается вопросом владельцу.
pub fn asks_owner(text: &str) -> bool {
    let last = text.trim_end().lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    last.ends_with('?') || last.ends_with("?»") || last.ends_with("?)")
}

/// Ход куратора закончился: продвижение, вопрос владельцу; дальше — пробуждение по плану.
/// `tools` — вызовов инструментов в ходе, `tokens` — контекст хода (для суточного предела).
pub fn on_turn_end(desk: &Arc<Desk>, pid: &str, last_text: &str, tools: usize, tokens: u64, auto_turn: bool) {
    let sig = signature(desk, pid);
    desk.board.memory.update(pid, &Agent::Curator, |m| {
        let a = &mut m.auto;
        if a.day != today() {
            a.day = today();
            a.day_turns = 0;
            a.day_tokens = 0;
        }
        if auto_turn {
            a.day_tokens += tokens;
        }
        let progressed = tools > 0 || sig != a.last_sig;
        a.no_progress = if progressed { 0 } else { a.no_progress + 1 };
        a.last_sig = sig;
        a.asked_owner = asks_owner(last_text);
    });
    // События, пришедшие во время хода, — одним сообщением; без них — «продолжай по плану», если
    // есть пункт для самого куратора (иначе `check` отметит ожидание и не разбудит).
    if super::wake::pending(desk, pid) > 0 {
        super::wake::kick(desk, pid);
    } else {
        schedule(desk, pid);
    }
    arm_fallback(desk, pid);
    // Будильник, пришедший во время хода, — после него.
    super::wake_subs::kick_alarms(desk, pid);
}

/// Владелец написал куратору: ожидающее пробуждение отменяется, стоп и счёт в час снимаются.
pub fn owner_wrote(desk: &Desk, pid: &str) {
    bump(desk, pid);
    crate::ext::owner_spoke(desk);
    desk.board.memory.update(pid, &Agent::Curator, |m| {
        m.auto.wakes.clear();
        m.auto.no_progress = 0;
        m.auto.stopped = None;
        m.auto.waiting = None;
        m.auto.asked_owner = false;
    });
}

/// Пауза куратора (владелец).
pub fn set_paused(desk: &Arc<Desk>, pid: &str, paused: bool) {
    bump(desk, pid);
    desk.board.memory.update(pid, &Agent::Curator, |m| {
        m.auto.paused = paused;
        if !paused {
            m.auto.stopped = None;
            m.auto.no_progress = 0;
            m.auto.wakes.clear();
        }
    });
    super::session::changed(desk, pid);
    if !paused {
        schedule(desk, pid);
        arm_fallback(desk, pid);
        super::wake_subs::kick_alarms(desk, pid);
    }
}

/// Отметки задач в тексте пункта: «#3 ●».
fn refs_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"#(\d{1,4})\s*([✓●○⏸✗])").unwrap())
}

/// Пункт отдан идущим задачам: в нём есть «#N ●» и нет ещё не запущенных «○» — продолжать по нему
/// куратору нечего, пока задача не даст событие.
pub fn delegated(step: &memory::Step) -> bool {
    let marks: Vec<String> = refs_re().captures_iter(&step.text).map(|c| c[2].to_string()).collect();
    marks.iter().any(|m| m == "●") && !marks.iter().any(|m| m == "○")
}

/// Пункт, по которому куратор продолжает сам: первый «сейчас», иначе первый «дальше» — не отданный задачам.
pub fn actionable(plan: &memory::Plan) -> Option<&memory::Step> {
    let free = |st: &str| plan.steps.iter().find(move |s| s.status == st && !delegated(s));
    free("doing").or_else(|| free("todo"))
}

/// Будить ли куратора событиями доски: активный режим включён, не на паузе и не встал, в плане есть
/// открытые пункты (в том числе ждущие).
pub fn wants_events(desk: &Desk, pid: &str) -> bool {
    if desk.config().board.auto.continue_secs == 0 || !desk.config().board.memory.enabled {
        return false;
    }
    let m = desk.board.memory.get(pid, &Agent::Curator);
    !m.auto.paused && m.auto.stopped.is_none() && !m.plan.active().is_empty()
}

/// Будить ли куратора подпиской или будильником: как [`wants_events`], но и при пустом плане.
pub fn wants_forced(desk: &Desk, pid: &str) -> bool {
    if desk.config().board.auto.continue_secs == 0 || !desk.config().board.memory.enabled {
        return false;
    }
    let m = desk.board.memory.get(pid, &Agent::Curator);
    !m.auto.paused && m.auto.stopped.is_none()
}

/// Чем будится куратор: по плану, событием доски, подпиской или будильником.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckMode {
    /// «Продолжай по плану»: нужен пункт для самого куратора.
    Plan,
    /// Событие доски: хватает открытых пунктов, в том числе ждущих.
    Event,
    /// Подписка или будильник: куратор сам просил разбудить — план и вопрос владельцу не мешают.
    Forced,
}

/// Можно ли будить куратора сейчас; `Ok` — текст текущего пункта.
pub async fn check(desk: &Arc<Desk>, pid: &str, s: &SessionState) -> Result<String, Block> {
    check_mode(desk, pid, s, CheckMode::Plan).await
}

/// `Event` — будит событие доски: хватает открытых пунктов (в том числе ждущих), «нет работы» — не стоп;
/// `Forced` — подписка или будильник: открытые пункты и вопрос владельцу не нужны.
async fn check_mode(desk: &Arc<Desk>, pid: &str, s: &SessionState, mode: CheckMode) -> Result<String, Block> {
    let event = mode != CheckMode::Plan;
    let cfg = &desk.config().board.auto;
    if cfg.continue_secs == 0 || !desk.config().board.memory.enabled {
        return Err(Block::Wait("активный режим выключен".into()));
    }
    let m = desk.board.memory.get(pid, &Agent::Curator);
    if m.auto.paused {
        return Err(Block::Wait("на паузе".into()));
    }
    if let Some(r) = &m.auto.stopped {
        return Err(Block::Wait(r.clone()));
    }
    if s.status == SessionStatus::Waiting {
        return Err(Block::Wait("ждёт твоего разрешения".into()));
    }
    if s.status != SessionStatus::Idle || s.turn.is_some() {
        return Err(Block::Wait(TURN_RUNNING.into()));
    }
    if s.loop_alert.is_some() {
        return Err(Block::Stop("сработала защита от петли".into()));
    }
    let plan = &m.plan;
    // Вопрос владельцу останавливает только свой пункт (waiting); вопрос, не привязанный к пункту, —
    // ждём ответа (иначе неизвестно, что он блокирует).
    if mode != CheckMode::Forced && m.auto.asked_owner && memory::owner_questions(plan).is_empty() {
        return Err(Block::Wait("ждёт ответа владельца на вопрос (не привязан к пункту плана)".into()));
    }
    let cur = match actionable(plan).cloned() {
        Some(c) => Some(c),
        None if event && (mode == CheckMode::Forced || !plan.active().is_empty()) => None,
        None => {
            let waits: Vec<String> = plan
                .steps
                .iter()
                .filter(|s| s.waiting() || (delegated(s) && matches!(s.status.as_str(), "doing" | "todo")))
                .map(|s| store::clip(s.note.as_deref().unwrap_or(&s.text), 80))
                .collect();
            if !waits.is_empty() {
                return Err(Block::Wait(format!("ждёт: {}", waits.join("; "))));
            }
            // Пустой или выполненный план — не поломка и не стоп: будить нечем, заметок и пушей нет,
            // следующее сообщение владельца начнёт новый заход.
            return Err(Block::Wait("в плане нет открытых пунктов".into()));
        }
    };
    if m.auto.no_progress >= cfg.no_progress_stop {
        return Err(Block::Stop(format!("{} хода подряд без продвижения", m.auto.no_progress)));
    }
    let hour_ago = chrono::Utc::now() - chrono::Duration::hours(1);
    let recent = m.auto.wakes.iter().filter(|t| chrono::DateTime::parse_from_rfc3339(t).is_ok_and(|t| t > hour_ago)).count();
    if recent as u32 >= cfg.per_hour {
        return Err(Block::Stop(format!("предел {} самостоятельных ходов в час", cfg.per_hour)));
    }
    if m.auto.day == today() {
        if m.auto.day_turns >= cfg.daily_turns {
            return Err(Block::Stop(format!("суточный предел {} ходов", cfg.daily_turns)));
        }
        if cfg.daily_tokens > 0 && m.auto.day_tokens >= cfg.daily_tokens {
            return Err(Block::Stop(format!("суточный предел {} токенов", cfg.daily_tokens)));
        }
    }
    // Модель: та, что сейчас, должна быть доступна (иначе — ждать переключения или сброса).
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    let model = s.model.clone().or_else(|| Some(desk.config().board.default_model.clone()));
    if let Some(why) = desk.failover.unavailable_now(&*env, model.as_deref(), crate::failover::Role::Curator).await {
        return Err(Block::Wait(format!("модель недоступна ({why}) — жду переключения или сброса")));
    }
    Ok(cur.map(|c| format!("[{}] {}", c.id, c.text)).unwrap_or_default())
}

/// Через паузу — попробовать разбудить (если владелец за это время не написал).
pub fn schedule(desk: &Arc<Desk>, pid: &str) {
    let secs = desk.config().board.auto.continue_secs;
    if secs == 0 || !desk.config().board.memory.enabled {
        return;
    }
    let g = gen(desk, pid);
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        if gen(&d, &p) != g {
            return;
        }
        let _ = try_wake(&d, &p).await;
    });
}

/// Разбудить куратора по плану сейчас. `Ok(true)` — сообщение ушло.
pub async fn try_wake(desk: &Arc<Desk>, pid: &str) -> Result<bool, Block> {
    wake_with(desk, pid, Kick::Plan).await
}

/// Разбудить куратора событиями доски (одним сообщением). Пределы и защита — те же, что у
/// пробуждения по плану; хватает открытых пунктов, даже если все ждут (событие и есть то, чего ждали).
pub async fn event_wake(desk: &Arc<Desk>, pid: &str, events: &[String]) -> Result<bool, Block> {
    event_wake_mode(desk, pid, events, false).await
}

/// `forced` — среди событий есть совпавшее с подпиской куратора: будит и при пустом плане.
pub async fn event_wake_mode(desk: &Arc<Desk>, pid: &str, events: &[String], forced: bool) -> Result<bool, Block> {
    wake_with(desk, pid, Kick::Events { lines: events, forced }).await
}

/// Будильники куратора (`wake_at`): ход с причинами. Пределы — те же; план не нужен.
pub async fn alarm_wake(desk: &Arc<Desk>, pid: &str, reasons: &[String]) -> Result<bool, Block> {
    wake_with(desk, pid, Kick::Alarm(reasons)).await
}

/// Чем будится куратор.
#[derive(Clone, Copy)]
enum Kick<'a> {
    Plan,
    Events { lines: &'a [String], forced: bool },
    Alarm(&'a [String]),
}

const PLAN_RULE: &str = "Need the owner's answer — do not stop: plan_update(id, status: waiting, waiting_for: owner, question: the question) and take the next unblocked item; waiting for an agent — waiting with a note; done — done and take the next one.";

async fn wake_with(desk: &Arc<Desk>, pid: &str, kick: Kick<'_>) -> Result<bool, Block> {
    let cur = desk.board.get(pid).curator.clone();
    let Some(s) = super::session::alive(desk, cur.session_id.as_deref()) else { return Err(Block::Wait("куратор не запущен".into())) };
    let mode = match kick {
        Kick::Plan => CheckMode::Plan,
        Kick::Events { forced: false, .. } => CheckMode::Event,
        Kick::Events { forced: true, .. } | Kick::Alarm(_) => CheckMode::Forced,
    };
    let events = matches!(kick, Kick::Events { .. } | Kick::Alarm(_));
    match check_mode(desk, pid, &s, mode).await {
        Ok(step) => {
            // Тихие события (`wake.rs`, режим actionable) — пачкой в этот ход.
            let quiet = if matches!(kick, Kick::Events { .. }) { super::wake::take_inbox(desk, pid) } else { vec![] };
            let (text, shown) = match kick {
                Kick::Plan => (format!("[S.L.V.S.] Continue with the plan: current item {step}. {PLAN_RULE}"), format!("▶ продолжаю по плану: {step}")),
                Kick::Alarm(reasons) => {
                    let next = if step.is_empty() { String::new() } else { format!(" Next in the plan: item {step}.") };
                    (format!("[S.L.V.S.] Your alarm (wake_at) went off:\n{}\n\nDo what you set it for.{next} {PLAN_RULE}", reasons.join("\n")), format!("⏰ будильник: {}", store::clip(&reasons.join("; "), 120)))
                }
                Kick::Events { lines: ev, .. } => {
                    let mut ev = ev.to_vec();
                    for q in &quiet {
                        if !ev.iter().any(|l| store::clip(l, 500) == *q) {
                            ev.push(q.clone());
                        }
                    }
                    let next = if step.is_empty() { "Plan items are waiting — mark what changed (plan_update) and advance the tasks.".to_string() } else { format!("Next in the plan: item {step}.") };
                    (
                        format!("[S.L.V.S.] Board events since the last turn:\n{}\n\nHandle them: answer agents (send_to_task), advance tasks (move_task), mark plan items. {next} {PLAN_RULE}", ev.join("\n")),
                        format!("▶ события доски ({})", ev.len()),
                    )
                }
            };
            let msg = memory::prepare_for(desk, pid, &Agent::Curator, OutgoingMessage { display_text: shown, with_context: false, prompt: text, images: vec![], attachments: vec![] });
            if desk.claude().send(&s.id, msg).await.is_err() {
                return Err(Block::Wait("сообщение не ушло".into()));
            }
            desk.board.metrics.wake(pid, if matches!(kick, Kick::Events { .. }) { super::metrics::WAKE_EVENT } else { super::metrics::WAKE_AUTO });
            desk.board.memory.update(pid, &Agent::Curator, |m| {
                if m.auto.day != today() {
                    m.auto.day = today();
                    m.auto.day_turns = 0;
                    m.auto.day_tokens = 0;
                }
                m.auto.day_turns += 1;
                m.auto.wakes.push(store::now());
                let n = m.auto.wakes.len();
                if n > 200 {
                    m.auto.wakes.drain(..n - 200);
                }
                m.auto.waiting = None;
            });
            super::session::changed(desk, pid);
            Ok(true)
        }
        Err(Block::Wait(r)) => {
            if !events {
                desk.board.memory.update(pid, &Agent::Curator, |m| m.auto.waiting = Some(r.clone()));
            }
            Err(Block::Wait(r))
        }
        Err(Block::Stop(r)) => {
            let first = desk.board.memory.update(pid, &Agent::Curator, |m| {
                let first = m.auto.stopped.is_none();
                m.auto.stopped = Some(r.clone());
                m.auto.waiting = None;
                first
            });
            if first {
                let text = format!("S.L.V.S.: куратор встал — {r}. Напиши ему, чтобы продолжить.");
                let _ = desk.claude().post_notice(&s.id, &text).await;
                let project = super::project_ctx(&desk.config(), pid).map(|c| c.name).unwrap_or_else(|| pid.to_string());
                desk.push.notify(&crate::types::PushMessage { title: format!("Куратор {project} встал"), body: r.clone(), url: format!("#/p/{pid}/board"), tag: format!("curator-auto-{pid}") }, None, true).await;
                super::session::changed(desk, pid);
            }
            Err(Block::Stop(r))
        }
    }
}

fn fb_gen(desk: &Desk, pid: &str) -> u64 {
    *fb_gens().lock().unwrap().get(&gen_key(desk, pid)).unwrap_or(&0)
}

/// Запасной таймер: после тишины `curatorWake.fallbackMinutes` проверить, не встал ли куратор.
/// Каждый ход и снятие паузы заводят его заново (прежний отменяется).
pub fn arm_fallback(desk: &Arc<Desk>, pid: &str) {
    let Some(every) = super::tuning::get(desk, pid).wake_fallback else { return };
    if desk.config().board.auto.continue_secs == 0 || !desk.config().board.memory.enabled {
        return;
    }
    let g = {
        let mut m = fb_gens().lock().unwrap();
        let e = m.entry(gen_key(desk, pid)).or_default();
        *e += 1;
        *e
    };
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            if fb_gen(&d, &p) != g || !fallback_once(&d, &p).await {
                return;
            }
        }
    });
}

/// Что запасная проверка видит на доске: `Some(причина)` — будить.
pub fn stall_reason(desk: &Desk, pid: &str) -> Option<String> {
    let m = desk.board.memory.get(pid, &Agent::Curator);
    if m.plan.active().is_empty() {
        return None;
    }
    if signature(desk, pid) != m.auto.last_sig {
        return Some("доска или план изменились после твоего хода".into());
    }
    if let Some(a) = actionable(&m.plan) {
        return Some(format!("пункт [{}] ждёт тебя", a.id));
    }
    // Пункт ждёт агента, а агенты не работают (фаза кончилась и ждёт решения, сессия закрылась…).
    // Ждёт владельца только пункт с вопросом ему; `waiting` без вопроса при простое агентов — застой.
    // Пункт, ждущий идущий запуск CI, — не застой: за запуском следит панель (`ci_watch.rs`).
    // Пункт под подпиской куратора или с будильником (`wake_subs.rs`) — разбудит подписка, не застой.
    // Пункт с вопросом владельцу ждёт его, даже если в тексте есть «#N ●» (задача отдана и ждёт
    // слияния владельцем): иначе таймер будил куратора каждые 10 минут ради «жду тебя».
    let waits_owner = |s: &memory::Step| s.waiting() && s.waiting_for.as_deref() == Some("owner") && s.question.is_some();
    let waits_agent = m.plan.steps.iter().filter(|s| !s.waits_ci() && !super::wake_subs::covers(&m.auto, s) && !waits_owner(s)).any(|s| s.waiting() || delegated(s));
    let b = desk.board.get(pid);
    let busy = b.tasks.iter().any(|t| matches!(t.status.as_str(), "planning" | "running" | "review") && matches!(t.phase_status.as_deref(), Some("working") | Some("queued") | Some("blocked")));
    (waits_agent && !busy).then(|| "пункты ждут агентов, но ни один агент не работает".into())
}

/// Одна проверка запасного таймера; `true` — проверять дальше.
async fn fallback_once(desk: &Arc<Desk>, pid: &str) -> bool {
    let m = desk.board.memory.get(pid, &Agent::Curator);
    if m.auto.paused || m.auto.stopped.is_some() {
        return false;
    }
    let Some(why) = stall_reason(desk, pid) else { return true };
    match event_wake(desk, pid, &[format!("[запасная проверка] {why}")]).await {
        Ok(_) => false, // конец хода заведёт таймер заново
        Err(Block::Wait(_)) => true,
        Err(Block::Stop(_)) => false,
    }
}

/// Для шапки чата: `active` · пункт 2/5, `waiting` · чего ждёт, `paused`, `stopped`, `off`.
pub fn status(desk: &Desk, pid: &str) -> Value {
    let m = desk.board.memory.get(pid, &Agent::Curator);
    let on = desk.config().board.auto.continue_secs > 0 && desk.config().board.memory.enabled;
    let line = m.plan.line();
    let lang = desk.config().lang;
    let (kind, text) = if !on {
        ("off", lang.tr("активный режим выключен", "active mode is off").to_string())
    } else if m.auto.paused {
        ("paused", lang.tr("на паузе", "paused").to_string())
    } else if let Some(r) = &m.auto.stopped {
        ("stopped", format!("{} {r}", lang.tr("встал:", "stopped:")))
    } else if let Some(r) = &m.auto.waiting {
        ("waiting", r.clone())
    } else if let Some(c) = m.plan.current() {
        let pos = line.as_deref().and_then(|l| l.strip_prefix("План: ")).and_then(|l| l.split(' ').next()).unwrap_or("").to_string();
        ("active", format!("{} {pos} · {}", lang.tr("активен · пункт", "active · step"), store::clip(&c.text, 60)))
    } else {
        ("idle", lang.tr("в плане нет открытых пунктов", "no open steps in the plan").to_string())
    };
    json!({ "kind": kind, "text": text, "paused": m.auto.paused, "dayTurns": m.auto.day_turns, "line": line })
}

/// Ответ владельца на вопрос по пункту плана: в пункт и сообщением куратору (пункт снова открыт,
/// текущий куратор не бросает — учтёт на следующем шаге).
pub async fn answer(desk: &Arc<Desk>, pid: &str, item: u32, text: &str) -> anyhow::Result<()> {
    let text = text.trim();
    if text.is_empty() {
        anyhow::bail!("Пустой ответ");
    }
    let step = memory::answer_item(desk, pid, item, text).ok_or_else(|| anyhow::anyhow!("Пункта [{item}] с вопросом нет"))?;
    owner_wrote(desk, pid);
    let s = super::session::ensure_curator(desk, pid, None).await?;
    memory::note_owner(desk, &s, text);
    let msg = OutgoingMessage {
        display_text: format!("Ответ на вопрос по пункту [{item}] «{}»: {text}", store::clip(&step.text, 80)),
        with_context: false,
        prompt: format!("[ответ владельца на вопрос по пункту [{item}] «{}»] {text}\nУчти его в пункте [{item}] (plan_update), текущий пункт не бросай.", step.text),
        images: vec![],
        attachments: vec![],
    };
    let msg = memory::prepare(desk, &s, msg);
    desk.claude().send(&s.id, msg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    memory::notify_plan(desk, pid, &Agent::Curator, &[format!("пункт {item}: ответ получен")]).await;
    Ok(())
}
