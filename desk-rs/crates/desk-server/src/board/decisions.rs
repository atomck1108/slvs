//! Вопросы владельцу пачками. Когда куратору и агентам нужны решения владельца почти одновременно —
//! вопрос по пункту плана (`waiting_for: owner`), задача, отданная владельцу (`escalate_to_user`),
//! разрешение, которое куратор отдал владельцу или не успел решить (не опасное и не публикация), —
//! они копятся коротким окном (`decisions.batchSeconds` проекта, по умолчанию 120 с; 0 — каждый
//! сразу) и уходят одной карточкой «Нужны решения (N)» в «Ждут решения» и одним push на телефон.
//! На каждый вопрос отвечают прямо в карточке; ответ уходит туда, откуда вопрос: в пункт плана
//! (`autopilot::answer`), сообщением агенту задачи (`send_to_task`) или решением запроса
//! разрешения (CLI агента). Срочное — опасные разрешения, публикация в git, остановка по бюджету —
//! идёт сразу, мимо окна ([`submit`] с `urgent`; опасное и публикация сюда вообще не попадают).
//!
//! Перезапуск панели: вопросы заново собираются из того, что лежит на диске ([`restore_after_restart`]) —
//! пункты плана куратора, ждущие владельца, и задачи, отданные владельцу, — одной карточкой на проект
//! без push; закрытые владельцем без ответа хранятся в `DATA_DIR/decisions.json` и не всплывают.
//! Устаревшее (задача удалена или в Done, пункт больше не ждёт) не поднимается: его нет в источнике.
//! Запросы разрешений с умершим процессом CLI не поднимаются — задача продолжается и спрашивает снова
//! (`engine::recover`, `resume.rs`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState, Remote};
use crate::approvals::{Approval, ApprovalKind, ApprovalState};
use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::Desk;

use super::store;

/// Ключ записи проекта: `{ "batchSeconds": 120 }`; читается на лету.
pub const LIVE_KEY: &str = "decisions";

/// Закрытые без ответа (`DATA_DIR/decisions.json`): `{ "dismissed": { ключ: текст } }`.
pub const FILE: &str = "decisions.json";

/// Окно по умолчанию, с.
pub const DEFAULT_WINDOW_SECS: u64 = 120;

/// Куда уходит ответ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Target {
    /// Пункт плана куратора.
    Plan { item: u32 },
    /// Агент задачи (сообщением владельца).
    Task { task: String },
    /// Запрос разрешения агента задачи.
    #[serde(rename_all = "camelCase")]
    Permit { task: String, session_id: String, request_id: String },
    /// Слияние задачи с правками защищённых путей (`protected.rs`).
    Protected { task: String, files: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub target: Target,
    /// Откуда: «Пункт [3] плана», «#12 Сборка», «Разрешение · #12».
    pub title: String,
    pub text: String,
    pub created_at: String,
    /// Карточка, в которую вопрос ушёл; `None` — копится в окне.
    pub digest: Option<String>,
    /// Ответ (или «ответили в чате»); `None` — ждёт.
    pub answered: Option<String>,
    pub urgent: bool,
}

impl Question {
    pub fn new(pid: &str, project_name: &str, target: Target, title: impl Into<String>, text: impl Into<String>) -> Question {
        Question {
            id: String::new(),
            project_id: pid.into(),
            project_name: project_name.into(),
            target,
            title: title.into(),
            text: text.into(),
            created_at: store::now(),
            digest: None,
            answered: None,
            urgent: false,
        }
    }

    /// Ключ: один открытый вопрос на пункт, задачу или запрос.
    pub fn key(&self) -> String {
        key_of(&self.project_id, &self.target)
    }
}

pub fn key_of(pid: &str, t: &Target) -> String {
    match t {
        Target::Plan { item } => format!("plan:{pid}:{item}"),
        Target::Task { task } => format!("task:{pid}:{task}"),
        Target::Permit { request_id, .. } => format!("permit:{request_id}"),
        Target::Protected { task, .. } => format!("protected:{pid}:{task}"),
    }
}

#[derive(Default)]
pub struct Decisions {
    items: Mutex<Vec<Question>>,
    /// Проекты, у которых идёт окно.
    timers: Mutex<HashSet<String>>,
    seq: AtomicU64,
    /// Сколько push разослано карточками (одна карточка — один push).
    pub pushes: AtomicU64,
    /// Закрытые владельцем без ответа: ключ → текст. Тот же вопрос тем же текстом больше не всплывает.
    dismissed: Mutex<std::collections::HashMap<String, String>>,
    /// `dismissed` изменился и ещё не записан.
    dismissed_dirty: std::sync::atomic::AtomicBool,
}

/// Сколько держать отвеченные вопросы (опоздавший ответ получает «уже отвечено»).
const KEEP: usize = 200;

impl Decisions {
    fn next(&self, prefix: &str) -> String {
        format!("{prefix}-{}-{}", chrono::Utc::now().timestamp_millis(), self.seq.fetch_add(1, Ordering::SeqCst))
    }

    /// Открытые вопросы (все проекты), старые первыми.
    pub fn open(&self) -> Vec<Question> {
        self.items.lock().unwrap().iter().filter(|q| q.answered.is_none()).cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<Question> {
        self.items.lock().unwrap().iter().find(|q| q.id == id).cloned()
    }

    pub fn of_digest(&self, digest: &str) -> Vec<Question> {
        self.items.lock().unwrap().iter().filter(|q| q.digest.as_deref() == Some(digest)).cloned().collect()
    }

    /// Добавить; тот же ключ, ещё не отвеченный, — обновить текст. `None` — уже был (обновлён).
    fn add(&self, mut q: Question) -> Option<Question> {
        let mut items = self.items.lock().unwrap();
        let key = q.key();
        {
            let mut dismissed = self.dismissed.lock().unwrap();
            match dismissed.get(&key) {
                Some(t) if *t == q.text => return None,
                Some(_) => {
                    dismissed.remove(&key);
                    self.dismissed_dirty.store(true, Ordering::SeqCst);
                }
                None => {}
            }
        }
        if let Some(old) = items.iter_mut().find(|x| x.answered.is_none() && x.key() == key) {
            old.text = q.text;
            return None;
        }
        q.id = self.next("q");
        let n = items.len();
        if n >= KEEP {
            if let Some(i) = items.iter().position(|x| x.answered.is_some()) {
                items.remove(i);
            }
        }
        items.push(q.clone());
        Some(q)
    }

    /// Вопросы проекта, накопленные окном, — в новую карточку. Неотвеченные вопросы прежних открытых
    /// карточек проекта (`merge`) переезжают в неё же: у проекта одна карточка, а не по карточке на окно.
    /// Нет новых вопросов — ничего не трогает.
    fn take_window(&self, pid: &str, only: Option<&str>, merge: &[String]) -> (String, Vec<Question>) {
        let id = self.next(&format!("decide-{}", crate::uploads::safe_segment(pid)));
        let mut items = self.items.lock().unwrap();
        let fresh = |q: &Question| q.project_id == pid && q.digest.is_none() && q.answered.is_none() && only.is_none_or(|o| o == q.id);
        if !items.iter().any(fresh) {
            return (id, Vec::new());
        }
        let mut out = Vec::new();
        for q in items.iter_mut() {
            let old = q.project_id == pid && q.answered.is_none() && q.digest.as_ref().is_some_and(|d| merge.contains(d));
            if old || fresh(q) {
                q.digest = Some(id.clone());
                out.push(q.clone());
            }
        }
        (id, out)
    }

    /// Отметить отвеченным. Возвращает вопрос, если это его закрыло.
    fn settle(&self, id_or_key: &str, answer: &str) -> Option<Question> {
        let mut items = self.items.lock().unwrap();
        let q = items.iter_mut().find(|q| q.answered.is_none() && (q.id == id_or_key || q.key() == id_or_key))?;
        q.answered = Some(store::clip(answer, 300));
        Some(q.clone())
    }

    fn reopen(&self, id: &str) {
        if let Some(q) = self.items.lock().unwrap().iter_mut().find(|q| q.id == id) {
            q.answered = None;
        }
    }

    fn set_answer(&self, id: &str, answer: &str) {
        if let Some(q) = self.items.lock().unwrap().iter_mut().find(|q| q.id == id) {
            q.answered = Some(store::clip(answer, 300));
        }
    }

    /// Записать закрытые без ответа, если они менялись.
    fn save_dismissed(&self, data_dir: &std::path::Path) {
        if !self.dismissed_dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let body = json!({ "dismissed": *self.dismissed.lock().unwrap() });
        if let Err(e) = crate::util::write_atomic(&data_dir.join(FILE), serde_json::to_vec_pretty(&body).unwrap_or_default()) {
            tracing::warn!("{FILE} не записан: {e}");
        }
    }

    /// Все вопросы карточки отвечены.
    fn digest_done(&self, digest: &str) -> bool {
        self.items.lock().unwrap().iter().filter(|q| q.digest.as_deref() == Some(digest)).all(|q| q.answered.is_some())
    }
}

/// Окно проекта (`decisions.batchSeconds` в записи проекта; 0 — без окна).
pub fn window(desk: &Desk, pid: &str) -> Duration {
    let entry = crate::project_store::stored_project(&desk.paths.data_dir, pid);
    let secs = entry.as_ref().and_then(|e| e[LIVE_KEY]["batchSeconds"].as_u64()).unwrap_or(DEFAULT_WINDOW_SECS).min(3600);
    Duration::from_secs(secs)
}

fn project_name(desk: &Desk, pid: &str) -> String {
    desk.config().project(pid).map(|p| p.name.clone()).unwrap_or_else(|| pid.to_string())
}

/// Новый вопрос владельцу: в окно проекта; срочный (или окно 0) — сразу своей карточкой.
pub fn submit(desk: &Arc<Desk>, q: Question, urgent: bool) -> Option<Question> {
    let pid = q.project_id.clone();
    let q = desk.board.decisions.add(Question { urgent, ..q });
    desk.board.decisions.save_dismissed(&desk.paths.data_dir);
    let q = q?;
    let win = window(desk, &pid);
    if urgent || win.is_zero() {
        let d = desk.clone();
        let only = q.id.clone();
        tokio::spawn(async move { flush(&d, &pid, Some(&only)).await });
        return Some(q);
    }
    if desk.board.decisions.timers.lock().unwrap().insert(pid.clone()) {
        let d = desk.clone();
        tokio::spawn(async move {
            tokio::time::sleep(win).await;
            d.board.decisions.timers.lock().unwrap().remove(&pid);
            flush(&d, &pid, None).await;
        });
    }
    Some(q)
}

fn digest_lines(qs: &[Question]) -> String {
    qs.iter().map(|q| format!("• {}: {}", q.title, store::clip(&q.text, 160))).collect::<Vec<_>>().join("\n")
}

/// Окно закрылось: накопленное — одной карточкой «Нужны решения (N)» и одним push.
pub async fn flush(desk: &Arc<Desk>, pid: &str, only: Option<&str>) -> Option<Approval> {
    flush_with(desk, pid, only, true).await
}

/// [`flush`]; `push: false` — карточка без уведомления (вопросы, о которых уже уведомляли до перезапуска).
async fn flush_with(desk: &Arc<Desk>, pid: &str, only: Option<&str>, push: bool) -> Option<Approval> {
    let earlier: Vec<String> = desk.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Digest && a.project_id == pid).map(|a| a.id).collect();
    let (id, qs) = desk.board.decisions.take_window(pid, only, &earlier);
    if qs.is_empty() {
        return None;
    }
    // Прежние карточки проекта: их вопросы уже в новой — закрыть, чтобы не висели лишними.
    for old in &earlier {
        if let crate::approvals::Claim::Won(a) = desk.approvals.resolve(old, ApprovalState::Answered, "merged") {
            crate::approvals::push_resolved(desk, a);
        }
    }
    let name = project_name(desk, pid);
    let req = ApprovalRequest {
        request_id: id.clone(),
        session_id: String::new(),
        project_id: pid.into(),
        task_key: None,
        session_title: String::new(),
        tool_name: format!("Нужны решения ({})", qs.len()),
        what: digest_lines(&qs),
        url: format!("#/p/{pid}/board?decisions={id}"),
        tag: format!("decide:{pid}"),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, name.clone());
    a.kind = ApprovalKind::Digest;
    a.url = req.url.clone();
    a.agent = "куратор".into();
    let a = desk.approvals.add(a)?;
    for q in &qs {
        if let Target::Permit { task, .. } | Target::Task { task } | Target::Protected { task, .. } = &q.target {
            desk.board.log(pid, task, "owner-ask", &format!("вопрос владельцу ушёл карточкой «{}»: {}", a.tool_name, store::clip(&q.text, 300)));
        }
    }
    if !push {
        return Some(a);
    }
    desk.board.decisions.pushes.fetch_add(1, Ordering::SeqCst);
    if desk.config().approvals.phone {
        desk.push.send_json(&crate::approvals::push_new_payload(&a), None).await;
    } else {
        let msg = crate::types::PushMessage { title: a.title(), body: a.body(), url: a.url.clone(), tag: a.tag() };
        desk.push.notify(&msg, None, false).await;
    }
    Some(a)
}

/// Карточка закрывается, когда отвечены все её вопросы.
fn close_digest(desk: &Desk, digest: Option<&str>, by: &str) -> Option<Approval> {
    let d = digest?;
    if !desk.board.decisions.digest_done(d) {
        return None;
    }
    match desk.approvals.resolve(d, ApprovalState::Answered, by) {
        crate::approvals::Claim::Won(a) => Some(a),
        _ => None,
    }
}

/// Вопрос решён мимо карточки (ответ в чате, CLI отозвал запрос, пункт плана сняли): закрыть его.
pub fn settle_elsewhere(desk: &Desk, key: &str, why: &str) {
    if let Some(q) = desk.board.decisions.settle(key, why) {
        close_digest(desk, q.digest.as_deref(), "chat");
    }
}

/// Вопросы по пунктам плана куратора — в окно; пункты, что больше не ждут владельца, — закрыть.
pub fn sync_plan(desk: &Arc<Desk>, pid: &str) {
    let plan = desk.board.memory.get(pid, &super::memory::Agent::Curator).plan;
    let open = super::memory::owner_questions(&plan);
    let name = project_name(desk, pid);
    for s in &open {
        let q = Question::new(pid, &name, Target::Plan { item: s.id }, format!("Пункт [{}] плана: {}", s.id, store::clip(&s.text, 80)), s.question.clone().unwrap_or_default());
        submit(desk, q, false);
    }
    let waiting: HashSet<String> = open.iter().map(|s| key_of(pid, &Target::Plan { item: s.id })).collect();
    let stale: Vec<String> = desk.board.decisions.open().into_iter().filter(|q| q.project_id == pid && matches!(q.target, Target::Plan { .. }) && !waiting.contains(&q.key())).map(|q| q.key()).collect();
    for k in stale {
        settle_elsewhere(desk, &k, "пункт больше не ждёт владельца");
    }
}

/// Задача отдана владельцу (`escalate_to_user`): вопрос — последний вопрос агента или причина.
pub fn task_escalated(desk: &Arc<Desk>, pid: &str, id: &str) {
    let Ok(t) = desk.board.task(pid, id) else { return };
    submit(desk, task_question(pid, &project_name(desk, pid), &t), false);
}

/// Начало причины `blocked` у задачи, отданной владельцу (`escalate_to_user`, `actions::ask_owner`).
pub const OWNER_REASON: &str = "нужен владелец";

fn task_question(pid: &str, name: &str, t: &store::Task) -> Question {
    let asked = t.history.iter().rev().find(|h| h.kind == "ask").map(|h| h.text.clone());
    let text = asked.or(t.blocked_reason.clone()).unwrap_or_else(|| OWNER_REASON.into());
    Question::new(pid, name, Target::Task { task: t.id.clone() }, format!("#{} {}", t.number, store::clip(&t.title, 80)), store::clip(&text, 1500))
}

/// Вопрос по задаче, которая сейчас ждёт владельца (после перезапуска): отданная владельцу или — когда
/// продолжение после перезапуска выключено — прерванная на запросе разрешения (`engine::recover`).
/// Задачи в Done, в Backlog, из agtx и уже идущие — не ждут.
fn waiting_task_question(desk: &Desk, pid: &str, name: &str, t: &store::Task) -> Option<Question> {
    if t.agtx.is_some() || !matches!(t.status.as_str(), "planning" | "running" | "review") {
        return None;
    }
    let reason = t.blocked_reason.as_deref().unwrap_or("");
    match t.phase_status.as_deref() {
        Some("blocked") if reason.starts_with(OWNER_REASON) => Some(task_question(pid, name, t)),
        Some("exited") if !desk.config().resume.after_restart && reason.starts_with(super::engine::RESTART_PERMIT_REASON) => Some(Question::new(
            pid,
            name,
            Target::Task { task: t.id.clone() },
            format!("#{} {}", t.number, store::clip(&t.title, 80)),
            format!("Агент стоял на запросе разрешения, панель перезапустилась — запрос пропал. Ответьте (например «продолжай»): задача продолжится, и агент спросит снова.\n{}", store::clip(reason, 400)),
        )),
        _ => None,
    }
}

/// После перезапуска панели: закрытые без ответа — из `decisions.json`; вопросы — заново из плана
/// куратора и доски (что ждёт владельца сейчас), одной карточкой на проект без push. Ответ уходит
/// туда же, куда ушёл бы до перезапуска: цели вопросов те же.
pub async fn restore_after_restart(desk: &Arc<Desk>) {
    let dec = &desk.board.decisions;
    let saved: std::collections::HashMap<String, String> = std::fs::read_to_string(desk.paths.data_dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| serde_json::from_value(v["dismissed"].clone()).ok())
        .unwrap_or_default();
    *dec.dismissed.lock().unwrap() = saved;
    let mut waiting = HashSet::new();
    for pid in desk.config().project_ids() {
        let name = project_name(desk, &pid);
        let mut qs = Vec::new();
        let plan = desk.board.memory.get(&pid, &super::memory::Agent::Curator).plan;
        for s in super::memory::owner_questions(&plan) {
            qs.push(Question::new(&pid, &name, Target::Plan { item: s.id }, format!("Пункт [{}] плана: {}", s.id, store::clip(&s.text, 80)), s.question.clone().unwrap_or_default()));
        }
        if desk.board.stored(&pid) {
            qs.extend(desk.board.get(&pid).tasks.iter().filter_map(|t| waiting_task_question(desk, &pid, &name, t)));
        }
        let mut added = false;
        for q in qs {
            waiting.insert(q.key());
            added |= dec.add(q).is_some();
        }
        if added {
            flush_with(desk, &pid, None, false).await;
        }
    }
    // Закрытое без ответа, что больше не ждёт, помнить незачем: файл не растёт.
    let mut d = dec.dismissed.lock().unwrap();
    let before = d.len();
    d.retain(|k, _| waiting.contains(k));
    if d.len() != before {
        dec.dismissed_dirty.store(true, Ordering::SeqCst);
    }
    drop(d);
    dec.save_dismissed(&desk.paths.data_dir);
}

/// Текст вопроса о разрешении: зачем (описание Bash), команда целиком или суть вызова, почему у владельца.
pub fn permit_text(req: &ApprovalRequest) -> String {
    let mut out = Vec::new();
    if let Some(d) = req.input.get("description").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()) {
        out.push(format!("Делает: {}", crate::approvals::one_line(d)));
    }
    let what = if req.tool_name == "Bash" && !req.detail.trim().is_empty() { req.detail.trim().to_string() } else { req.what.trim().to_string() };
    out.push(what);
    if let Some(e) = req.escalated.as_deref().filter(|e| !e.trim().is_empty()) {
        out.push(format!("Почему у вас: {}", e.trim()));
    }
    out.join("\n")
}

/// Разрешение, которое уходит владельцу не срочно: вопросом в окно (карточки в «Ждут решения» нет —
/// ответ из карточки «Нужны решения»). `false` — срочное, пусть идёт как раньше.
pub fn permit_escalated(desk: &Arc<Desk>, task: &str, req: &ApprovalRequest, project_name: &str) -> bool {
    // Вопрос и план — своей карточкой: в пачке на варианты не ответить.
    if req.dangerous || super::permits::publishes(req) || matches!(req.tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode") || window(desk, &req.project_id).is_zero() {
        return false;
    }
    let number = desk.board.task(&req.project_id, task).map(|t| format!("#{} «{}» · ", t.number, store::clip(t.title.trim(), 60))).unwrap_or_default();
    let q = Question::new(
        &req.project_id,
        project_name,
        Target::Permit { task: task.into(), session_id: req.session_id.clone(), request_id: req.request_id.clone() },
        format!("Разрешение · {number}{}", req.tool_name),
        store::clip(&permit_text(req), 1500),
    );
    submit(desk, q, false);
    true
}

/// Владелец закрыл вопрос без ответа: никуда не уходит (ни в план, ни агенту), карточка закрывается,
/// когда в ней не осталось открытых. Разрешения так не закрыть — агент ждал бы ответа вечно.
pub fn dismiss(desk: &Arc<Desk>, qid: &str, by: &str) -> anyhow::Result<Value> {
    let q = desk.board.decisions.get(qid).ok_or_else(|| anyhow::anyhow!("Вопроса нет (панель перезапускалась?)"))?;
    if matches!(q.target, Target::Permit { .. } | Target::Protected { .. }) {
        anyhow::bail!("Разрешение закрывается кнопками «Разрешить» или «Отклонить»");
    }
    let Some(q) = desk.board.decisions.settle(qid, "закрыто без ответа") else {
        return Ok(json!({ "ok": true, "already": true }));
    };
    desk.board.decisions.dismissed.lock().unwrap().insert(q.key(), q.text.clone());
    desk.board.decisions.dismissed_dirty.store(true, Ordering::SeqCst);
    desk.board.decisions.save_dismissed(&desk.paths.data_dir);
    if let Target::Task { task } = &q.target {
        desk.board.log(&q.project_id, task, "owner-ask", "владелец закрыл вопрос без ответа");
    }
    if let Some(a) = close_digest(desk, q.digest.as_deref(), by) {
        crate::approvals::push_resolved(desk, a);
    }
    Ok(json!({ "ok": true, "already": false }))
}

/// Ответ владельца на вопрос: туда, откуда вопрос.
pub async fn answer(desk: &Arc<Desk>, qid: &str, text: &str, decision: Option<&str>, by: &str) -> anyhow::Result<Value> {
    let q = desk.board.decisions.get(qid).ok_or_else(|| anyhow::anyhow!("Вопроса нет (панель перезапускалась?)"))?;
    if let Some(a) = &q.answered {
        return Ok(json!({ "ok": true, "already": true, "answered": a }));
    }
    let text = text.trim();
    let pending = |d: &Option<String>| d.as_deref().and_then(|d| desk.approvals.get(d)).is_some_and(|a| a.state == ApprovalState::Pending);
    let was_pending = pending(&q.digest);
    // Отмечен заранее: ответ по пути (пункт плана, сообщение агенту) сам закрыл бы вопрос «в чате».
    // Первый ответ решает (compare-and-set), второй — «уже отвечено».
    if desk.board.decisions.settle(qid, if text.is_empty() { "…" } else { text }).is_none() {
        let a = desk.board.decisions.get(qid).and_then(|q| q.answered).unwrap_or_default();
        return Ok(json!({ "ok": true, "already": true, "answered": a }));
    }
    let routed = route_answer_to(desk, &q, text, decision).await;
    let (routed, summary) = match routed {
        Ok(r) => r,
        Err(e) => {
            desk.board.decisions.reopen(qid);
            return Err(e);
        }
    };
    desk.board.decisions.set_answer(qid, &summary);
    close_digest(desk, q.digest.as_deref(), by);
    if was_pending && !pending(&q.digest) {
        if let Some(a) = q.digest.as_deref().and_then(|d| desk.approvals.get(d)) {
            crate::approvals::push_resolved(desk, a);
        }
    }
    Ok(json!({ "ok": true, "already": false, "routed": routed, "answered": summary }))
}

async fn route_answer_to(desk: &Arc<Desk>, q: &Question, text: &str, decision: Option<&str>) -> anyhow::Result<(&'static str, String)> {
    let pid = q.project_id.as_str();
    Ok(match &q.target {
        Target::Plan { item } => {
            super::autopilot::answer(desk, pid, *item, text).await?;
            ("plan", text.to_string())
        }
        Target::Task { task } => {
            if text.is_empty() {
                anyhow::bail!("Пустой ответ");
            }
            super::engine::send_to_task(desk, pid, task, text, &[], "owner").await?;
            ("task", text.to_string())
        }
        Target::Permit { task, session_id, request_id } => {
            let allow = match decision {
                Some("allow") => true,
                Some("deny") => false,
                _ => anyhow::bail!("Нужно decision: allow или deny"),
            };
            let ans = if allow {
                PermissionAnswer::Allow { remember: None, answers: None, mode: None }
            } else {
                PermissionAnswer::Deny { message: Some(if text.is_empty() { "Владелец отклонил это действие.".into() } else { format!("Владелец отклонил: {text}") }) }
            };
            let ok = desk.claude().answer(session_id, request_id, ans).await.is_ok();
            let what = if !ok {
                "агент уже не ждёт".to_string()
            } else if allow {
                "разрешено".to_string()
            } else {
                "отклонено".to_string()
            };
            desk.board.log(pid, task, "permit", &format!("разрешение {request_id}: владелец — {what} (карточка «Нужны решения»)"));
            if ok {
                super::session::set_phase(desk, pid, task, "working", None);
                super::session::changed(desk, pid);
            }
            ("permit", what)
        }
        Target::Protected { task, files } => {
            let allow = match decision {
                Some("allow") => true,
                Some("deny") => false,
                _ => anyhow::bail!("Нужно decision: allow или deny"),
            };
            ("protected", super::protected::answer(desk, pid, task, files, allow, text).await?)
        }
    })
}

// ---------- маршруты ----------

/// `GET /api/decisions?digest=<id>` — вопросы карточки (без `digest` — все открытые).
async fn route_list(State(desk): State<AppState>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    let list = match q.get("digest") {
        Some(d) => desk.board.decisions.of_digest(d),
        None => desk.board.decisions.open(),
    };
    Json(json!({ "questions": list })).into_response()
}

#[derive(Deserialize)]
struct AnswerBody {
    #[serde(default)]
    text: String,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    by: Option<String>,
}

/// `POST /api/decisions/:qid/answer {text, decision?}`.
async fn route_answer(State(desk): State<AppState>, Extension(remote): Extension<Remote>, UrlPath(qid): UrlPath<String>, body: Bytes) -> Result<Response, ApiError> {
    let b: AnswerBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let by = if remote.0 { "phone".to_string() } else { b.by.filter(|x| matches!(x.as_str(), "pc" | "phone" | "ui")).unwrap_or_else(|| "ui".into()) };
    let v = answer(&desk, &qid, &b.text, b.decision.as_deref(), &by).await.map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    Ok(Json(v).into_response())
}

/// `POST /api/decisions/:qid/dismiss` — закрыть без ответа.
async fn route_dismiss(State(desk): State<AppState>, Extension(remote): Extension<Remote>, UrlPath(qid): UrlPath<String>) -> Result<Response, ApiError> {
    let by = if remote.0 { "phone" } else { "ui" };
    let v = dismiss(&desk, &qid, by).map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    Ok(Json(v).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/decisions", get(route_list))
        .route("/api/decisions/{qid}/answer", post(route_answer))
        .route("/api/decisions/{qid}/dismiss", post(route_dismiss))
}
