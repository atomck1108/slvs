//! Сжатие контекста куратора и агентов доски: раз работа сводится к плану и записям
//! (`memory.rs`), большой разговор не нужен.
//!
//! 1. **Предел вывода инструментов** у источника (имена проверены по Claude Code 2.1.325):
//!    настройка `bashOutputMaxChars` (`--settings`), переменные `BASH_MAX_OUTPUT_LENGTH` и
//!    `MAX_MCP_OUTPUT_TOKENS`.
//! 2. **Раннее сжатие с учётом плана**: ход кончился, контекст больше `compactAt` (50 %) окна
//!    модели — между ходами панель шлёт `/compact <что сохранить>`. Запасной порог CLI —
//!    `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` (на 20 пунктов выше), окно модели не из Claude —
//!    `CLAUDE_CODE_AUTO_COMPACT_WINDOW` (CLI сам его не знает).
//! 3. **Очистка контекста** (куратор и агенты): контекст больше `rollAfterTokens`, план выполнен или
//!    владелец начал новую тему, а прежнее записано в плане и на доске — в тот же чат уходит `/clear`:
//!    процесс, сессия панели и лента те же, модель просто не получает старого; следующее сообщение
//!    несёт передачу дел. Прежние id разговора лежат в `parts` и показываются выше в той же ленте.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::claude_api::{OutgoingMessage, SessionState, SessionStatus};
use crate::Desk;

use super::memory::{self, Agent};
use super::store;

/// `board.context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextConfig {
    /// Символов вывода Bash в контекст (`bashOutputMaxChars`, Claude Code держит 4000–128000).
    pub bash_max_output: u64,
    /// Токенов вывода инструмента MCP (`MAX_MCP_OUTPUT_TOKENS`).
    pub mcp_max_tokens: u64,
    /// Сжимать между ходами, когда контекст больше стольких процентов окна; 0 — не сжимать самим.
    pub compact_at: u64,
    /// Новый разговор куратора, когда контекст больше стольких токенов; 0 — только по окну модели.
    pub roll_after_tokens: u64,
    pub auto_roll_on_topic: bool,
    pub auto_roll_on_plan_done: bool,
    /// Предел запроса провайдера (байт) по маршруту или части id (`requestLimits: {"cursor": 4194304}`):
    /// перед `--resume` больший разговор начинается заново с передачей дел (`desk_claude::oversize`).
    pub request_limits: Vec<(String, u64)>,
    /// Доля предела, после которой не `--resume` (`preflightPct`, 70; 0 — не проверять).
    pub preflight_pct: u64,
    /// Бюджет выжимки прежнего разговора в передаче дел, токены (`handoffTokens`, 16000; 0 — без выжимки).
    pub handoff_tokens: u64,
}

impl Default for ContextConfig {
    fn default() -> Self {
        let limits = desk_claude::oversize::ContextLimits::default();
        ContextConfig {
            bash_max_output: 12_000,
            mcp_max_tokens: 10_000,
            compact_at: 50,
            roll_after_tokens: 0,
            auto_roll_on_topic: true,
            auto_roll_on_plan_done: true,
            request_limits: limits.request_limits,
            preflight_pct: limits.preflight_pct,
            handoff_tokens: limits.handoff_tokens,
        }
    }
}

impl ContextConfig {
    pub fn from_value(v: &Value) -> ContextConfig {
        let d = ContextConfig::default();
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        let b = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        ContextConfig {
            bash_max_output: n("bashMaxOutput").unwrap_or(d.bash_max_output),
            mcp_max_tokens: n("mcpMaxTokens").unwrap_or(d.mcp_max_tokens),
            compact_at: n("compactAt").map(|x| x.min(95)).unwrap_or(d.compact_at),
            roll_after_tokens: n("rollAfterTokens").unwrap_or(d.roll_after_tokens),
            auto_roll_on_topic: b("autoRollOnTopic", d.auto_roll_on_topic),
            auto_roll_on_plan_done: b("autoRollOnPlanDone", d.auto_roll_on_plan_done),
            request_limits: match v.get("requestLimits").and_then(Value::as_object) {
                // Заданное владельцем поверх встроенного (cursor — 4 МиБ): `0` выключает предел маршрута.
                Some(m) => {
                    let mut out: Vec<(String, u64)> = d.request_limits.into_iter().filter(|(k, _)| !m.contains_key(k)).collect();
                    out.extend(m.iter().filter_map(|(k, v)| v.as_u64().map(|n| (k.to_ascii_lowercase(), n))));
                    out
                }
                None => d.request_limits,
            },
            preflight_pct: n("preflightPct").map(|x| x.min(100)).unwrap_or(d.preflight_pct),
            handoff_tokens: n("handoffTokens").map(|x| x.min(200_000)).unwrap_or(d.handoff_tokens),
        }
    }
}

/// Что сохранить при сжатии (`/compact <это>`).
pub const COMPACT_INSTRUCTIONS: &str = "Keep verbatim: the agent's plan (the «[ТВОЙ ПЛАН — приоритет]» block: items, statuses, current item), decisions and agreements, open questions to the owner and agents, the owner's last request, touched files and why. Do not retell command output, file contents or code search — one line each: what was done and what came out.";

/// Окружение и настройки Claude Code для куратора и агента доски на модели `model`.
pub fn apply(desk: &Desk, setup: &mut crate::claude_api::SessionSetup, model: Option<&str>) {
    let c = &desk.config().board.context;
    let mut env: Vec<(String, String)> = Vec::new();
    if c.bash_max_output > 0 {
        let n = c.bash_max_output.clamp(4000, 128_000);
        env.push(("BASH_MAX_OUTPUT_LENGTH".into(), n.to_string()));
        setup.settings = Some(json!({ "bashOutputMaxChars": n }).to_string());
    }
    if c.mcp_max_tokens > 0 {
        env.push(("MAX_MCP_OUTPUT_TOKENS".into(), c.mcp_max_tokens.to_string()));
    }
    if c.compact_at > 0 {
        env.push(("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE".into(), (c.compact_at + 20).min(95).to_string()));
    }
    // Окно модели не из Claude CLI не знает (считает 200k): сжатие опоздало бы.
    if let Some(m) = model.filter(|m| !desk_claude::model_env::is_claude_subscription(Some(m))) {
        if let Some(w) = desk.failover.cfg.context_window(m).filter(|w| *w >= 100_000) {
            env.push(("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), w.to_string()));
        }
    }
    for (k, v) in env {
        if !setup.env.iter().any(|(x, _)| *x == k) {
            setup.env.push((k, v));
        }
    }
}

fn window(desk: &Desk, s: &SessionState) -> u64 {
    let m = s.model.clone().unwrap_or_else(|| desk.config().board.default_model.clone());
    desk.failover.cfg.context_window(&m).unwrap_or(200_000)
}

/// Для шапки чата: «контекст 38 % · сжатие при 50 %».
pub fn usage(desk: &Desk, s: &SessionState) -> Value {
    let w = window(desk, s);
    let pct = s.context_tokens.map(|t| (t * 100 / w.max(1)).min(999));
    json!({ "tokens": s.context_tokens, "window": w, "percent": pct, "compactAt": desk.config().board.context.compact_at, "compactions": s.compactions })
}

fn pending() -> &'static std::sync::Mutex<std::collections::HashMap<String, u32>> {
    static P: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// Между ходами: контекст больше порога — сжать (`/compact`) или начать новую часть разговора.
/// `true` — что-то запущено (активный режим подождёт этот ход).
pub async fn on_turn_end(desk: &Arc<Desk>, agent: &Agent, s: &SessionState) -> bool {
    let c = &desk.config().board.context;
    let Some(used) = s.context_tokens else { return false };
    if agent == &Agent::Curator && c.roll_after_tokens > 0 && used > c.roll_after_tokens {
        return clear_conversation(desk, s, &format!("контекст {used} токенов больше rollAfterTokens")).await;
    }
    if c.compact_at == 0 || used * 100 <= window(desk, s) * c.compact_at {
        return false;
    }
    compact(desk, s, "контекст больше порога").await
}

/// Сжать разговор сейчас: `/compact` с тем, что сохранить (один раз на сжатие).
pub async fn compact(desk: &Arc<Desk>, s: &SessionState, why: &str) -> bool {
    {
        let mut p = pending().lock().unwrap();
        if p.get(&s.id) == Some(&s.compactions) {
            return false; // уже просили, CLI ещё не сжал
        }
        p.insert(s.id.clone(), s.compactions);
    }
    if let Some(a) = Agent::of(desk, s) {
        memory::spawn_checkpoint(desk, &s.project_id, &a, "перед сжатием");
    }
    let text = format!("/compact {COMPACT_INSTRUCTIONS}");
    // Без текста для ленты: служебный ход, видно только «сжимаю контекст» в полосе хода.
    let msg = OutgoingMessage { display_text: String::new(), with_context: false, prompt: text, images: vec![], attachments: vec![] };
    tracing::info!("сессия {}: /compact ({why}), контекст {:?}", s.id, s.context_tokens);
    desk.claude().send(&s.id, msg).await.is_ok()
}

// ---------- агенты задач ----------

/// Сессии агентов, где идёт `/compact` от панели: его итог — не фаза доски (автопуть, отчёт,
/// прогресс и заметка куратору его не видят).
/// Снятие отметки будит ждущих её конца (`wait_compacted`).
#[derive(Default)]
struct Compacting {
    sids: std::sync::Mutex<std::collections::HashSet<String>>,
    done: tokio::sync::Notify,
}

fn compacting() -> &'static Compacting {
    static C: std::sync::OnceLock<Compacting> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

fn mark_compacting(sid: &str) {
    compacting().sids.lock().unwrap().insert(sid.to_string());
}

/// Итог хода сессии `sid` — от `/compact` панели (и отметка снята).
pub fn take_compacting(sid: &str) -> bool {
    let c = compacting();
    let had = c.sids.lock().unwrap().remove(sid);
    if had {
        c.done.notify_waiters();
    }
    had
}

pub fn is_compacting(sid: &str) -> bool {
    compacting().sids.lock().unwrap().contains(sid)
}

/// Сжать разговор агента задачи (`/compact`, итог — не фаза). `true` — отправлено.
pub async fn compact_agent(desk: &Arc<Desk>, s: &SessionState, why: &str) -> bool {
    mark_compacting(&s.id);
    let sent = compact(desk, s, why).await;
    if !sent {
        take_compacting(&s.id);
    }
    sent
}

/// Дождаться конца `/compact` агента (итог пришёл — отметки нет); не дольше `max`.
pub async fn wait_compacted(sid: &str, max: Duration) {
    let done = async {
        loop {
            // Подписка до проверки: снятие отметки между ними не теряется.
            let woken = compacting().done.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if !is_compacting(sid) {
                break;
            }
            woken.await;
        }
    };
    let _ = tokio::time::timeout(max, done).await;
    take_compacting(sid);
}

/// Безопасная точка агента — граница фазы (перед сообщением фазы): контекст больше `rollAfterTokens`
/// — `/clear` в том же чате; больше `compactAt` % окна — `/compact` с учётом плана и ожидание его
/// итога. Возвращает сессию, в которую слать фазу (та же).
pub async fn before_phase(desk: &Arc<Desk>, sid: &str) -> String {
    if is_compacting(sid) {
        wait_compacted(sid, Duration::from_secs(600)).await;
    }
    let Some(s) = desk.claude().session(sid) else { return sid.to_string() };
    if s.status != SessionStatus::Idle || s.turn.is_some() || !desk.config().board.memory.enabled {
        return sid.to_string();
    }
    let c = &desk.config().board.context;
    let Some(used) = s.context_tokens else { return sid.to_string() };
    if c.roll_after_tokens > 0 && used > c.roll_after_tokens {
        if clear_conversation(desk, &s, &format!("контекст {used} токенов больше rollAfterTokens")).await {
            wait_compacted(sid, Duration::from_secs(60)).await;
        }
        return sid.to_string();
    }
    if c.compact_at > 0 && used * 100 > window(desk, &s) * c.compact_at && compact_agent(desk, &s, "контекст больше порога (граница фазы)").await {
        wait_compacted(sid, Duration::from_secs(600)).await;
    }
    sid.to_string()
}

/// Между ходами агента (фаза закончена, перехода не ждёт): сжать, если контекст больше порога.
pub async fn agent_idle(desk: &Arc<Desk>, pid: &str, task_id: &str, sid: &str) {
    let Ok(t) = desk.board.task(pid, task_id) else { return };
    if t.pending_phase.is_some() || t.phase_status.as_deref() == Some("working") || t.session_id.as_deref() != Some(sid) {
        return;
    }
    let c = &desk.config().board.context;
    let Some(s) = desk.claude().session(sid).filter(|s| s.status == SessionStatus::Idle && s.turn.is_none()) else { return };
    if c.compact_at > 0 && desk.config().board.memory.enabled && s.context_tokens.is_some_and(|u| u * 100 > window(desk, &s) * c.compact_at) {
        compact_agent(desk, &s, "контекст больше порога (между ходами)").await;
    }
}

/// Очистить контекст разговора: в тот же чат уходит `/clear` (процесс CLI и сессия панели те же,
/// id разговора у CLI новый). Прежний id — в `parts` (лента его показывает выше), следующее сообщение
/// несёт передачу дел (план, записи, доска). Только между ходами; `false` — не очищено.
/// Пока идёт очистка (снимок состояния моделью — до десятков секунд), сообщения в этот чат видны в
/// ленте сразу и ждут в очереди сессии; служебный ход `/clear` в ленте не показывается.
pub async fn clear_conversation(desk: &Arc<Desk>, s: &SessionState, why: &str) -> bool {
    let Some(agent) = Agent::of(desk, s) else { return false };
    if s.status != SessionStatus::Idle || s.turn.is_some() || !desk.config().board.memory.enabled {
        return false;
    }
    if desk.claude().begin_clear(&s.id).await.is_err() {
        return false;
    }
    clear_held(desk, s, &agent, why).await
}

/// Очистка после `begin_clear`: снимок, `/clear`, передача дел. `end_clear` — в любом исходе.
async fn clear_held(desk: &Arc<Desk>, s: &SessionState, agent: &Agent, why: &str) -> bool {
    let backend = desk.claude();
    let pid = s.project_id.as_str();
    let _ = backend.post_notice(&s.id, &format!("Очищаю контекст: {why}. Сначала записываю состояние — сообщения уйдут сразу после очистки.")).await;
    memory::checkpoint_before(desk, pid, agent, "перед очисткой контекста").await;
    let task = matches!(agent, Agent::Task(_));
    if task {
        mark_compacting(&s.id);
    }
    // Пока писали снимок, сессия могла начать ход (агент разбужен доской) — тогда не очищаем.
    let idle = backend.session(&s.id).is_some_and(|x| x.status == SessionStatus::Idle && x.turn.is_none());
    if !idle || backend.clear_context(&s.id).await.is_err() {
        if task {
            take_compacting(&s.id);
        }
        let _ = backend.end_clear(&s.id, None).await;
        let _ = backend.post_notice(&s.id, "Контекст не очищен: сессия занята — разговор продолжается как был.").await;
        return false;
    }
    // Следующее сообщение — после того, как CLI сбросил разговор (команда идёт отдельным ходом).
    // Ждём по событиям сессии (подписка до проверки — смена состояния между ними не теряется).
    if let Ok(mut events) = backend.subscribe(&s.id) {
        let idle = async {
            while backend.session(&s.id).is_some_and(|x| x.status != SessionStatus::Idle || x.turn.is_some()) {
                if events.recv().await.is_none() {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(15), idle).await;
    }
    desk.board.memory.update(pid, agent, |m| m.cleared_plan_next_id = Some(m.plan.next_id));
    if let Some(o) = &s.sdk_session_id {
        desk.board.memory.update(pid, agent, |m| {
            if !m.parts.contains(o) {
                m.parts.push(o.clone());
            }
            let n = m.parts.len();
            if n > 20 {
                m.parts.drain(..n - 20);
            }
        });
    }
    if let Some(o) = &s.sdk_session_id {
        memory::attach_turns(desk, pid, agent, o, &s.cwd).await;
    }
    let handoff = memory::handoff_now(desk, pid, agent, &format!("контекст очищен ({why}) — прежнее в плане, записях и на доске"));
    let _ = backend.post_notice(&s.id, &format!("Контекст очищен: {why}. Чат тот же, модель старого не видит — прежнее в плане и на доске.")).await;
    let _ = backend.end_clear(&s.id, handoff).await;
    tracing::info!("сессия {}: /clear ({why}), прежний разговор {:?}", s.id, s.sdk_session_id);
    super::session::changed(desk, pid);
    true
}

/// Лента чата при запуске: прежние части разговора (после `/clear`, смены провайдера) и текущий — одним чатом.
pub async fn history_with_parts(desk: &Arc<Desk>, pid: &str, agent: &Agent, current: Option<&str>, cwd: &str) -> Vec<crate::claude_api::ChatItem> {
    let backend = desk.claude();
    let parts = desk.board.memory.get(pid, agent).parts;
    let older: Vec<&String> = parts.iter().filter(|p| Some(p.as_str()) != current).collect();
    let mut out = Vec::new();
    for p in older.iter().rev().take(3).rev() {
        out.extend(backend.load_history(p, cwd).await.unwrap_or_default());
    }
    if let Some(c) = current {
        out.extend(backend.load_history(c, cwd).await.unwrap_or_default());
    }
    out
}

/// Новый процесс куратора с новым разговором (только когда `/clear` не помогает: другое окно у новой
/// модели). Прежний разговор — в `parts`, новый начинается с передачи дел.
pub async fn roll_curator(desk: &Arc<Desk>, pid: &str, model: Option<String>, why: &str) -> anyhow::Result<SessionState> {
    memory::checkpoint_before(desk, pid, &Agent::Curator, "перед новой частью разговора").await;
    let old = super::session::release_curator(desk, pid, None).await?;
    if let Some(o) = &old {
        desk.board.memory.update(pid, &Agent::Curator, |m| {
            if !m.parts.contains(o) {
                m.parts.push(o.clone());
            }
            let n = m.parts.len();
            if n > 20 {
                m.parts.drain(..n - 20);
            }
        });
        memory::attach_turns(desk, pid, &Agent::Curator, o, "").await;
    }
    let s = super::session::ensure_curator(desk, pid, model).await?;
    memory::mark_handoff(desk, pid, &Agent::Curator, &format!("контекст очищен ({why}) — прежнее в плане, записях и на доске"));
    let _ = desk
        .claude()
        .post_notice(&s.id, &format!("Контекст очищен: {why} — прежнее в плане и на доске."))
        .await;
    tracing::info!("доска {pid}: новая часть разговора куратора ({why}), прежняя {old:?}");
    super::session::changed(desk, pid);
    Ok(s)
}

/// Перед сообщением владельца куратору: очистить контекст в том же чате, если план выполнен или это
/// новая тема, а прежнее записано.
/// Не ждёт очистки: сообщение владельца (его отправят следом) встаёт в очередь сессии и сразу видно
/// в ленте, а снимок состояния, `/clear` и передача дел идут в фоне.
pub async fn maybe_clear_before_owner(desk: &Arc<Desk>, s: &SessionState, text: &str) {
    if Agent::of(desk, s) != Some(Agent::Curator) || !desk.config().board.memory.enabled {
        return;
    }
    let pid = s.project_id.as_str();
    let why = match roll_candidate(desk, pid, s, text) {
        Roll::No => return,
        Roll::AskTopic(why) => why,
    };
    if desk.claude().begin_clear(&s.id).await.is_err() {
        return;
    }
    let (d, st, t) = (desk.clone(), s.clone(), text.to_string());
    tokio::spawn(async move {
        let why = topic_reason(&d, &st, &t, why).await;
        match why {
            Some(why) => {
                clear_held(&d, &st, &Agent::Curator, &why).await;
            }
            None => {
                let _ = d.claude().end_clear(&st.id, None).await;
            }
        }
    });
}

/// Решение без вызова модели: не очищать или спросить модель, новая ли это работа. Выполненный план
/// сам по себе не повод: владелец может отвечать на вопрос модели или продолжать начатое, а пустой план
/// значит лишь, что модель не добавила в него новых пунктов.
enum Roll {
    No,
    /// Спросить модель; в `Some` — причина очистки, если новая работа (план выполнен), иначе «новая тема».
    AskTopic(Option<String>),
}

fn roll_candidate(desk: &Desk, pid: &str, s: &SessionState, text: &str) -> Roll {
    let c = &desk.config().board.context;
    // Только между ходами и с разговором, который есть что очищать.
    if s.status != SessionStatus::Idle || s.turn.is_some() || s.context_tokens.unwrap_or(0) < 20_000 {
        return Roll::No;
    }
    let m = desk.board.memory.get(pid, &Agent::Curator);
    let plan = &m.plan;
    if plan.is_empty() {
        return Roll::No;
    }
    if plan.active().is_empty() {
        // План выполнен: чистим один раз, пока он не изменился. Иначе каждое сообщение владельца
        // вызывало бы новую очистку, а «новая тема» без открытых пунктов бессмысленна.
        if c.auto_roll_on_plan_done && m.cleared_plan_next_id != Some(plan.next_id) && text.trim().chars().count() >= 12 {
            return Roll::AskTopic(Some("план выполнен".into()));
        }
        return Roll::No;
    }
    // Прежнее должно быть записано: агент обновлял план или записи на этом ходу (или был снимок).
    if !c.auto_roll_on_topic || text.trim().chars().count() < 12 || m.turns_since_update > 0 {
        return Roll::No;
    }
    Roll::AskTopic(None)
}

/// Причина очистки, если сообщение — новая работа (`None` — нет или не понять).
async fn topic_reason(desk: &Arc<Desk>, s: &SessionState, text: &str, plan_done: Option<String>) -> Option<String> {
    let pid = s.project_id.as_str();
    let plan = desk.board.memory.get(pid, &Agent::Curator).plan;
    let last = desk.claude().last_assistant_text(&s.id);
    match new_topic(desk, pid, &plan.block(&Agent::Curator), last.as_deref(), text).await {
        Some(true) => Some(plan_done.unwrap_or_else(|| "новая тема".into())),
        _ => None,
    }
}

/// Почему можно начать заново (`None` — нельзя или не нужно).
pub async fn roll_reason(desk: &Arc<Desk>, pid: &str, s: &SessionState, text: &str) -> Option<String> {
    let _ = pid;
    match roll_candidate(desk, &s.project_id, s, text) {
        Roll::No => None,
        Roll::AskTopic(why) => topic_reason(desk, s, text, why).await,
    }
}

/// Дешёвый вызов модели: сообщение — новая работа, не связанная с открытыми пунктами плана, последним
/// словом модели (вопрос к владельцу, просьба уточнить) и начатым делом? Ответ на вопрос модели,
/// «да», «делай», правка и продолжение — не новая работа. `None` — не понять (модель недоступна):
/// не очищать.
pub async fn new_topic(desk: &Arc<Desk>, pid: &str, plan: &str, last: Option<&str>, text: &str) -> Option<bool> {
    if let Some(f) = TOPIC_HOOK.get() {
        return f(text);
    }
    let target = crate::cliproxy::cliproxy_target(&*desk.env).ok()?;
    let mut models = desk.config().board.memory.summarizer.clone();
    if models.is_empty() {
        let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
        models = desk.failover.usable(&*env, pid, crate::failover::Role::Curator).await;
    }
    let body = |m: &str| {
        json!({
            "model": m, "max_tokens": 10,
            "messages": [
                { "role": "system", "content": "Answer with one word. NEW — the owner's message starts new work that has nothing to do with the open plan items and with the assistant's last message. RELATED — anything else: an answer to the assistant's question or a choice among its options, approval, a correction, a request to continue, redo, check, commit or push what was just discussed, a follow-up about the previous work. When in doubt, RELATED. A finished or empty plan does not make a message NEW." },
                { "role": "user", "content": format!("PLAN:\n{plan}\n\nASSISTANT'S LAST MESSAGE:\n{}\n\nOWNER'S MESSAGE:\n{}", store::clip(last.unwrap_or("(none)"), 1500), store::clip(text, 2000)) }
            ]
        })
    };
    for m in models.iter().take(2) {
        if let Ok(a) = crate::model_router::spend_as(pid, "service/topic", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body(m), Duration::from_secs(8))).await {
            let a = a.to_uppercase();
            if a.contains("NEW") {
                return Some(true);
            }
            if a.contains("RELATED") {
                return Some(false);
            }
        }
    }
    None
}

/// Тесты: ответ классификатора без сети.
pub static TOPIC_HOOK: std::sync::OnceLock<fn(&str) -> Option<bool>> = std::sync::OnceLock::new();
