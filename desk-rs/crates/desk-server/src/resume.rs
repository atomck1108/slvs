//! Продолжение работы после перезапуска панели (обновление, выход, SIGTERM, падение).
//!
//! **До закрытия** панель пишет `DATA_DIR/resume.json` (атомарно): для каждой живой сессии — шёл ли
//! ход, ждала ли она разрешения, неотправленные сообщения владельца из очереди, модель (и запасная,
//! если сессия переключена); для задач своей доски — колонку, фазу и очередь. Снимок пишется и на
//! ходу, раз в `persistSeconds` при изменениях (на случай падения), и последним — при закрытии
//! (`RunningServer::close`, SIGTERM, `POST /api/update/prepare-restart` из скрипта обновления).
//!
//! **После запуска**, когда сервер и CLIProxy готовы (проверка списка моделей с паузами 2 → 30 с),
//! панель сама, по одному с паузой `gapSeconds`:
//! * агенты задач, чей ход прервал перезапуск, — тот же разговор (`--resume`) на той же модели и
//!   сообщение «Панель перезапущена — продолжай этап … с того места» с планом; место — по
//!   `maxParallel` и зависимостям; задачи, где фаза закончилась, идут дальше автопутём;
//! * куратор — если шёл его ход или в плане есть открытый незаблокированный пункт (активный режим);
//! * обычные чаты, где шёл ход, — «продолжай с того места, где остановился» (один раз); сообщения
//!   из очереди уходят.
//!
//! Не продолжаются: закрытые владельцем, куратор на паузе, замороженные задачи, ждавшие разрешения
//! (им — уведомление), снимок старше `maxAgeHours`. Модель не меняется: сессия поднимается на той,
//! на которой работала (`last_model.rs`); переключение — только то, что сделал бы `failover.rs`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::board::memory::Agent;
use crate::claude_api::{OutgoingMessage, PermissionMode, SessionState, SessionStatus, TaskFilter};
use crate::claude_stop::QueuedMessage;
use crate::Desk;

pub const FILE: &str = "resume.json";
/// Снимок, который уже прочитан при запуске (для разбора).
pub const LAST_FILE: &str = "resume.last.json";

/// `resume` в конфиге.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeConfig {
    /// Продолжать работу после перезапуска сама (`afterRestart`, по умолчанию да).
    pub after_restart: bool,
    /// Старше стольких часов — не продолжать (`maxAgeHours`, 24; хранится в секундах).
    pub max_age_secs: u64,
    /// Пауза между продолжениями, чтобы не было всплеска (`gapSeconds`, 6).
    pub gap_secs: u64,
    /// Сколько ждать готовности CLIProxy (`readySeconds`, 300; 0 — не ждать).
    pub ready_secs: u64,
    /// Снимок на ходу раз в столько секунд (`persistSeconds`, 10; 0 — только при закрытии).
    pub persist_secs: u64,
    /// Текст обычному чату.
    pub continue_text: String,
}

impl Default for ResumeConfig {
    fn default() -> Self {
        ResumeConfig {
            after_restart: true,
            max_age_secs: 24 * 3600,
            gap_secs: 6,
            ready_secs: 300,
            persist_secs: 10,
            continue_text: "Панель перезапущена — продолжай с того места, где остановился.".into(),
        }
    }
}

impl ResumeConfig {
    pub fn from_config(v: &Value) -> ResumeConfig {
        let d = ResumeConfig::default();
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        ResumeConfig {
            after_restart: v.get("afterRestart").and_then(Value::as_bool).unwrap_or(d.after_restart),
            max_age_secs: v.get("maxAgeHours").and_then(Value::as_f64).filter(|h| h.is_finite() && *h > 0.0).map(|h| (h * 3600.0).min(1e9) as u64).unwrap_or(d.max_age_secs),
            gap_secs: n("gapSeconds").map(|x| x.min(600)).unwrap_or(d.gap_secs),
            ready_secs: n("readySeconds").map(|x| x.min(3600)).unwrap_or(d.ready_secs),
            persist_secs: n("persistSeconds").map(|x| x.min(3600)).unwrap_or(d.persist_secs),
            continue_text: v.get("continueText").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).unwrap_or(d.continue_text),
        }
    }
}

/// Состояние перезапуска в памяти панели.
#[derive(Default)]
pub struct RestartState {
    /// Панель закрывается (с этого момента): закрытие сессий — не «агент вышел».
    closing: Mutex<Option<Instant>>,
    /// Почему закрывается: `update`, `quit`, `signal`.
    reason: Mutex<Option<String>>,
    /// Подпись продолжения: «Продолжено после перезапуска (обновление до abc1234)».
    label: Mutex<Option<String>>,
    /// Последний записанный снимок (без времени) и когда — запись только при изменениях.
    last: Mutex<Option<(String, Instant)>>,
    pub resuming: AtomicBool,
}

impl RestartState {
    /// Панель закрывается (отметка живёт минуту: если закрытие не случилось — всё как обычно).
    pub fn shutting_down(&self) -> bool {
        self.closing.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    }
    pub fn begin_shutdown(&self, reason: &str) {
        *self.closing.lock().unwrap() = Some(Instant::now());
        let mut r = self.reason.lock().unwrap();
        if r.is_none() || reason == "update" {
            *r = Some(reason.to_string());
        }
    }
    fn reason(&self) -> String {
        self.reason.lock().unwrap().clone().unwrap_or_else(|| "running".into())
    }
    /// Заметка в продолженной сессии.
    pub fn notice(&self) -> String {
        self.label.lock().unwrap().clone().unwrap_or_else(|| "Продолжено после перезапуска панели".into())
    }
    fn set_label(&self, l: String) {
        *self.label.lock().unwrap() = Some(l);
    }
}

// ---------- снимок ----------

/// Сессия в снимке.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnap {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub task_key: Option<String>,
    pub title: String,
    /// `chat`, `curator`, `task`.
    pub kind: String,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_model: Option<String>,
    /// Сессия на запасной модели: своя, причина.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_reason: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub cwd: String,
    pub in_turn: bool,
    /// Ждала разрешения владельца: что именно.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<QueuedMessage>,
}

/// Задача своей доски в снимке.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSnap {
    pub project_id: String,
    pub task_id: String,
    pub number: u64,
    pub title: String,
    pub status: String,
    pub phase_status: Option<String>,
    pub pending_phase: Option<String>,
    pub frozen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// `DATA_DIR/resume.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub version: u32,
    pub at: String,
    /// `running` (на ходу), `update`, `quit`, `signal`.
    pub reason: String,
    /// Коммит панели, которая писала снимок.
    pub commit: Option<String>,
    pub sessions: Vec<SessionSnap>,
    pub tasks: Vec<TaskSnap>,
}

fn parse(t: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(t).ok().map(|t| t.with_timezone(&Utc))
}

/// Коммит установленной панели.
pub fn current_commit(desk: &Desk) -> Option<String> {
    crate::update::baked_commit().or_else(|| desk.updater.install_info().map(|i| i.commit)).filter(|c| !c.is_empty())
}

fn kind_of(desk: &Desk, s: &SessionState) -> &'static str {
    if crate::board::session::task_of_key(s.task_key.as_deref()).is_some() {
        return "task";
    }
    if s.coordinator && crate::board::native(&desk.config(), &s.project_id) && desk.board.get(&s.project_id).curator.session_id.as_deref() == Some(s.id.as_str()) {
        return "curator";
    }
    "chat"
}

/// Снимок живых сессий и досок сейчас.
pub fn capture(desk: &Desk, reason: &str) -> Snapshot {
    let backend = desk.claude();
    let switched = desk.failover.snapshot().switched;
    let approvals = desk.approvals.pending();
    let mut sessions = Vec::new();
    for s in backend.active_sessions(None, TaskFilter::Any) {
        if matches!(s.status, SessionStatus::Closed | SessionStatus::Error) {
            continue;
        }
        let w = switched.iter().find(|w| w.session_id == s.id || (w.sdk_session_id.is_some() && w.sdk_session_id == s.sdk_session_id));
        let waits: Vec<String> = approvals.iter().filter(|a| a.session_id == s.id).map(|a| a.summary.clone()).collect();
        sessions.push(SessionSnap {
            session_id: s.id.clone(),
            sdk_session_id: s.sdk_session_id.clone(),
            project_id: s.project_id.clone(),
            task_key: s.task_key.clone(),
            title: s.title.clone(),
            kind: kind_of(desk, &s).into(),
            model: s.model.clone(),
            launch_model: s.launch_model.clone(),
            preferred_model: w.and_then(|w| w.preferred.clone()),
            failover_reason: w.map(|w| w.reason.clone()),
            permission_mode: s.permission_mode,
            cwd: s.cwd.clone(),
            in_turn: s.turn.is_some() || matches!(s.status, SessionStatus::Running),
            approvals: if s.status == SessionStatus::Waiting && waits.is_empty() { vec!["разрешение".into()] } else { waits },
            queued: backend.queued_message(&s.id).map(QueuedMessage::from),
        });
    }
    let mut tasks = Vec::new();
    for pid in board_projects(desk) {
        if !desk.board.stored(&pid) {
            continue;
        }
        for t in &desk.board.get(&pid).tasks {
            if !matches!(t.status.as_str(), "planning" | "running" | "review") {
                continue;
            }
            tasks.push(TaskSnap {
                project_id: pid.clone(),
                task_id: t.id.clone(),
                number: t.number,
                title: t.title.clone(),
                status: t.status.clone(),
                phase_status: t.phase_status.clone(),
                pending_phase: t.pending_phase.clone(),
                frozen: t.frozen,
                model: t.failover_model.clone().or(t.launched_model.clone()).filter(|m| !m.is_empty()),
            });
        }
    }
    Snapshot { version: 1, at: crate::util::iso_now(), reason: reason.into(), commit: current_commit(desk), sessions, tasks }
}

fn board_projects(desk: &Desk) -> Vec<String> {
    desk.config().project_ids()
}

/// Записать снимок атомарно (файл рядом и rename).
pub fn write(data_dir: &std::path::Path, snap: &Snapshot) -> std::io::Result<()> {
    crate::util::write_atomic(&data_dir.join(FILE), serde_json::to_vec_pretty(snap).unwrap_or_default())
}

/// Снять снимок и записать (на ходу — только если что-то изменилось или прошло 5 минут).
pub fn save_now(desk: &Desk, reason: &str, force: bool) {
    let snap = capture(desk, reason);
    let body = serde_json::to_string(&Snapshot { at: String::new(), ..snap.clone() }).unwrap_or_default();
    {
        let last = desk.restart.last.lock().unwrap();
        if !force && last.as_ref().is_some_and(|(b, t)| *b == body && t.elapsed() < Duration::from_secs(300)) {
            return;
        }
    }
    match write(&desk.paths.data_dir, &snap) {
        Ok(()) => *desk.restart.last.lock().unwrap() = Some((body, Instant::now())),
        Err(e) => tracing::warn!("снимок для продолжения не записан: {e}"),
    }
}

/// Панель закрывается: отметка и последний снимок (до закрытия сессий).
pub fn on_shutdown(desk: &Desk, reason: &str) {
    desk.restart.begin_shutdown(reason);
    let reason = desk.restart.reason();
    save_now(desk, &reason, true);
}

/// Прочитать снимок прошлого запуска (и убрать его в `resume.last.json`).
pub fn take(data_dir: &std::path::Path) -> Option<Snapshot> {
    let path = data_dir.join(FILE);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::rename(&path, data_dir.join(LAST_FILE));
    serde_json::from_str(&text).ok()
}

/// Снимок на ходу (на случай падения).
pub fn spawn_persist(desk: &Arc<Desk>) -> tokio::task::JoinHandle<()> {
    let d = desk.clone();
    tokio::spawn(async move {
        let every = d.config().resume.persist_secs;
        if every == 0 {
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_secs(every)).await;
            if !d.restart.shutting_down() {
                save_now(&d, "running", false);
            }
        }
    })
}

// ---------- что продолжать ----------

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Агент задачи: продолжить этап той же сессией.
    Task { project: String, task: String },
    /// Фаза закончилась — дальше автопуть.
    Advance { project: String, task: String },
    /// Перезапуск прервал ворота качества — прогнать их заново (`board::gate_resume`).
    Gate { project: String, task: String },
    /// Куратор: шёл ход (`mid_turn`) или план с открытым пунктом.
    Curator { project: String, mid_turn: bool, model: Option<String> },
    /// Обычный чат: шёл ход и/или ждут сообщения владельца.
    Chat(SessionSnap),
    /// Ждала разрешения: уведомить, не продолжать.
    Approval(SessionSnap),
}

fn fresh(at: Option<&str>, now: DateTime<Utc>, max_age_secs: u64) -> bool {
    at.and_then(parse).is_some_and(|t| (now - t).num_seconds() <= max_age_secs as i64)
}

/// Что продолжать: по снимку (может не быть — первый запуск после старой версии) и доскам сейчас
/// (после `board::engine::recover`).
pub fn plan(desk: &Desk, snap: Option<&Snapshot>, now: DateTime<Utc>) -> Vec<Action> {
    let cfg = &desk.config().resume;
    let snap_fresh = snap.is_some_and(|s| fresh(Some(&s.at), now, cfg.max_age_secs));
    let mut out = Vec::new();
    // Агенты задач.
    for pid in board_projects(desk) {
        if !crate::board::native(&desk.config(), &pid) || !desk.board.stored(&pid) {
            continue;
        }
        let b = desk.board.get(&pid);
        let auto = crate::board::engine::ctx(desk, &pid).is_ok_and(|c| crate::board::engine::auto_on(desk, &c));
        for t in &b.tasks {
            if crate::board::gate_resume::interrupted(t) {
                out.push(Action::Gate { project: pid.clone(), task: t.id.clone() });
                continue;
            }
            if t.frozen || t.agtx.is_some() || !matches!(t.status.as_str(), "planning" | "running" | "review") || t.pending_phase.is_some() {
                continue;
            }
            let was_working = snap_fresh && snap.is_some_and(|s| s.tasks.iter().any(|x| x.project_id == pid && x.task_id == t.id && x.phase_status.as_deref() == Some("working") && !x.frozen));
            let cut_by_restart = t.phase_status.as_deref() == Some("exited")
                && t.blocked_reason.as_deref().is_some_and(|r| r.starts_with(crate::board::engine::RESTART_REASON))
                && fresh(Some(&t.updated_at), now, cfg.max_age_secs);
            let phase = t.phase_status.as_deref();
            if (cut_by_restart || (was_working && matches!(phase, Some("exited") | Some("working")))) && phase != Some("blocked") {
                out.push(Action::Task { project: pid.clone(), task: t.id.clone() });
            } else if auto && phase == Some("ready") && fresh(Some(&t.updated_at), now, cfg.max_age_secs) {
                out.push(Action::Advance { project: pid.clone(), task: t.id.clone() });
            }
        }
    }
    let sessions: Vec<&SessionSnap> = if snap_fresh { snap.map(|s| s.sessions.iter().collect()).unwrap_or_default() } else { vec![] };
    // Ждали разрешения — уведомить (куратор и чаты). Задачи не нужно: `board::engine::recover` перевёл
    // их в «ход прерван», выше они продолжаются, и агент спрашивает снова.
    for s in sessions.iter().filter(|s| !s.approvals.is_empty() && s.kind != "task") {
        out.push(Action::Approval((*s).clone()));
    }
    // Кураторы.
    for pid in board_projects(desk) {
        if !crate::board::native(&desk.config(), &pid) {
            continue;
        }
        let snap_cur = sessions.iter().find(|s| s.kind == "curator" && s.project_id == pid);
        if snap_cur.is_some_and(|s| !s.approvals.is_empty()) {
            continue;
        }
        let m = desk.board.memory.get(&pid, &Agent::Curator);
        if m.auto.paused {
            continue;
        }
        let mid_turn = snap_cur.is_some_and(|s| s.in_turn || s.queued.is_some());
        let auto_on = desk.config().board.auto.continue_secs > 0 && desk.config().board.memory.enabled;
        let open = auto_on && m.auto.stopped.is_none() && m.plan.current().is_some();
        if mid_turn || open {
            out.push(Action::Curator { project: pid.clone(), mid_turn, model: snap_cur.and_then(|s| s.model.clone()) });
        }
    }
    // Обычные чаты.
    for s in sessions.iter().filter(|s| s.kind == "chat" && s.approvals.is_empty() && (s.in_turn || s.queued.is_some()) && s.sdk_session_id.is_some()) {
        out.push(Action::Chat((*s).clone()));
    }
    out
}

// ---------- после запуска ----------

/// Готовы ли CLIProxy и модели: проверка с паузами 2, 4, 8 … 30 с, не дольше `readySeconds`.
async fn wait_ready(desk: &Arc<Desk>) -> bool {
    let limit = Duration::from_secs(desk.config().resume.ready_secs);
    if limit.is_zero() {
        return true;
    }
    let started = Instant::now();
    let mut pause = Duration::from_secs(2);
    loop {
        if desk.models.get(desk.env.clone(), vec![], true).await.is_ok_and(|i| i.ok) {
            return true;
        }
        if started.elapsed() >= limit {
            tracing::warn!("продолжение после перезапуска: CLIProxy не ответил за {} с — продолжаю всё равно", limit.as_secs());
            return false;
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(30));
    }
}

async fn wait_idle(desk: &Desk, id: &str) -> bool {
    for _ in 0..240 {
        match desk.claude().session(id).map(|s| s.status) {
            Some(SessionStatus::Idle) => return true,
            Some(SessionStatus::Closed | SessionStatus::Error) | None => return false,
            _ => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
    false
}

fn label(desk: &Desk, snap: Option<&Snapshot>) -> String {
    let now = current_commit(desk);
    let short = |c: &str| c.chars().take(7).collect::<String>();
    match (snap.and_then(|s| s.commit.as_deref()), now.as_deref()) {
        (Some(a), Some(b)) if a != b => format!("Продолжено после перезапуска (обновление до {})", short(b)),
        (_, Some(b)) if snap.is_some_and(|s| s.reason == "update") => format!("Продолжено после перезапуска (обновление до {})", short(b)),
        _ => "Продолжено после перезапуска панели".into(),
    }
}

/// Итог продолжения (для уведомления и тестов).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub curators: usize,
    pub tasks: usize,
    pub queued_tasks: usize,
    pub chats: usize,
    pub approvals: usize,
}

impl Report {
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.curators > 0 {
            parts.push(if self.curators == 1 { "куратор".to_string() } else { format!("кураторы: {}", self.curators) });
        }
        let tasks = self.tasks + self.queued_tasks;
        if tasks > 0 {
            parts.push(crate::util::plural(tasks as i64, "задача", "задачи", "задач"));
        }
        if self.chats > 0 {
            parts.push(crate::util::plural(self.chats as i64, "чат", "чата", "чатов"));
        }
        if parts.is_empty() {
            return None;
        }
        Some(format!("Продолжено после обновления: {}", parts.join(", ")))
    }
}

/// После запуска: дождаться готовности и продолжить по плану (с паузами).
pub async fn run(desk: Arc<Desk>, snap: Option<Snapshot>) -> Report {
    let mut report = Report::default();
    desk.restart.set_label(label(&desk, snap.as_ref()));
    if !desk.config().resume.after_restart {
        return report;
    }
    let actions = plan(&desk, snap.as_ref(), Utc::now());
    if actions.is_empty() {
        return report;
    }
    desk.restart.resuming.store(true, Ordering::SeqCst);
    wait_ready(&desk).await;
    let gap = Duration::from_secs(desk.config().resume.gap_secs);
    let mut first = true;
    for a in actions {
        if !first && !gap.is_zero() && !matches!(a, Action::Approval(_)) {
            tokio::time::sleep(gap).await;
        }
        first = false;
        match a {
            Action::Task { project, task } => match crate::board::engine::resume_after_restart(&desk, &project, &task).await {
                Ok(true) => report.tasks += 1,
                Ok(false) => {
                    if desk.board.task(&project, &task).is_ok_and(|t| t.pending_phase.is_some()) {
                        report.queued_tasks += 1;
                    }
                }
                Err(e) => tracing::warn!("продолжение задачи {project}/{task}: {e:#}"),
            },
            Action::Gate { project, task } => {
                // Ворота идут минуты (проверки, ревью): не держат продолжение остальных.
                let d = desk.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::board::gate_resume::resume(&d, &project, &task).await {
                        tracing::warn!("ворота задачи {project}/{task} после перезапуска: {e:#}");
                    }
                });
                report.tasks += 1;
            }
            Action::Advance { project, task } => {
                let report_text = desk.board.task(&project, &task).ok().and_then(|t| t.last_report).unwrap_or_default();
                crate::board::engine::auto_advance(desk.clone(), project.clone(), task.clone(), report_text).await;
                report.tasks += 1;
            }
            Action::Curator { project, mid_turn, model } => match resume_curator(&desk, &project, mid_turn, model).await {
                Ok(true) => report.curators += 1,
                Ok(false) => {}
                Err(e) => tracing::warn!("продолжение куратора {project}: {e:#}"),
            },
            Action::Chat(s) => match resume_chat(&desk, &s).await {
                Ok(()) => report.chats += 1,
                Err(e) => tracing::warn!("продолжение чата {}: {e:#}", s.title),
            },
            Action::Approval(s) => {
                notify_approval(&desk, &s).await;
                report.approvals += 1;
            }
        }
    }
    desk.restart.resuming.store(false, Ordering::SeqCst);
    if let Some(body) = report.summary() {
        let msg = crate::types::PushMessage { title: "S.L.V.S. продолжает работу".into(), body, url: "#/".into(), tag: "resume-after-restart".into() };
        desk.push.notify(&msg, None, true).await;
    }
    report
}

async fn resume_curator(desk: &Arc<Desk>, pid: &str, mid_turn: bool, model: Option<String>) -> anyhow::Result<bool> {
    // Модель — та, на которой куратор работал (снимок, иначе последняя его разговора).
    let s = crate::board::session::ensure_curator(desk, pid, model.filter(|m| !m.is_empty())).await?;
    if !wait_idle(desk, &s.id).await {
        anyhow::bail!("куратор не поднялся");
    }
    let _ = desk.claude().post_notice(&s.id, &desk.restart.notice()).await;
    if mid_turn {
        let text = "[S.L.V.S.] The panel restarted — continue from where you stopped (by the plan).";
        let msg = OutgoingMessage { display_text: "▶ продолжаю после перезапуска".into(), with_context: false, prompt: text.into(), images: vec![], attachments: vec![] };
        let msg = crate::board::memory::prepare_for(desk, pid, &Agent::Curator, msg);
        desk.claude().send(&s.id, msg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        return Ok(true);
    }
    match crate::board::autopilot::try_wake(desk, pid).await {
        Ok(woke) => Ok(woke),
        Err(b) => {
            tracing::info!("куратор {pid} после перезапуска не разбужен: {b:?}");
            Ok(false)
        }
    }
}

async fn resume_chat(desk: &Arc<Desk>, s: &SessionSnap) -> anyhow::Result<()> {
    let sdk = s.sdk_session_id.clone().ok_or_else(|| anyhow::anyhow!("нет id Claude Code"))?;
    // Та же модель, что была: явно (не модель по умолчанию и не выбор в панели).
    let model = s.model.clone().or_else(|| desk.last_models.for_sdk(Some(&sdk)));
    let id = crate::app::reopen_session(desk, &s.project_id, s.task_key.clone(), &sdk, model, s.permission_mode).await?;
    if !wait_idle(desk, &id).await {
        anyhow::bail!("сессия не поднялась");
    }
    let _ = desk.claude().post_notice(&id, &desk.restart.notice()).await;
    let cont = desk.config().resume.continue_text.clone();
    let msg: OutgoingMessage = match (&s.queued, s.in_turn) {
        (Some(q), true) => {
            let mut m: OutgoingMessage = q.clone().into();
            m.prompt = format!("{cont}\n\n{}", m.prompt);
            m
        }
        (Some(q), false) => q.clone().into(),
        (None, _) => OutgoingMessage { display_text: cont.clone(), with_context: false, prompt: cont, images: vec![], attachments: vec![] },
    };
    let state = desk.claude().session(&id).ok_or_else(|| anyhow::anyhow!("сессия закрылась"))?;
    // Остановка Claude на 95 % и переключение моделей решают как обычно (очередь до сброса или запасная).
    match crate::claude_stop_desk::gate_message(desk, &state, &msg, false).await {
        Ok(true) => Ok(()),
        Ok(false) => desk.claude().send(&id, msg).await.map_err(|e| anyhow::anyhow!("{e}")),
        Err(_) => Ok(()), // в очереди остановки Claude: уйдёт после сброса
    }
}

async fn notify_approval(desk: &Arc<Desk>, s: &SessionSnap) {
    let what = s.approvals.join("; ");
    let msg = crate::types::PushMessage {
        title: format!("Ждёт твоего решения: {}", crate::board::store::clip(&s.title, 60)),
        body: format!("До перезапуска ждал разрешения: {}. Запрос пропал вместе с процессом — открой чат и напиши «продолжай» (или «Вернуть в работу»), он спросит снова.", crate::board::store::clip(&what, 200)),
        url: format!("#/p/{}", s.project_id),
        tag: format!("resume-approval-{}", s.sdk_session_id.as_deref().unwrap_or(&s.session_id)),
    };
    desk.push.notify(&msg, None, true).await;
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
