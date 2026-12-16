//! Разрешения агентов доски у проектов с автопутём: решает куратор.
//!
//! Любой запрос разрешения агента задачи, который правила «в рамках проекта» (`desk_claude::autonomy`)
//! не пропустили сами, уходит куратору — заметкой «[доска]» с id запроса и вызовом целиком: обычный,
//! опасный (`ApprovalRequest::dangerous`, помечен «ОПАСНО», allow — только с причиной), вопрос агента
//! (`AskUserQuestion`: allow с `answers`) и план (`ExitPlanMode`). Куратор отвечает инструментом
//! `answer_permission` (allow / deny / escalate). Владельцу напрямую идут только запросы без задачи
//! (сам куратор, чаты) и у проектов с git `ask` публикация (`git push`, `gh pr create/merge`,
//! `glab mr create/merge`). Проекты различаются только настройками (`git`), особых правил по имени
//! проекта нет. Куратор не ответил за `board.curatorPermitMinutes` (по умолчанию 10) — запрос уходит
//! владельцу («Ждут решения», уведомления ПК и телефона).
//!
//! Пока запрос у куратора, карточка в чате задачи остаётся: владелец может ответить сам, тогда
//! запрос снимается с куратора ([`forget`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, bail};
use serde_json::{json, Value};

use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::config::GitPolicy;
use crate::Desk;

use super::session::{self, curator_note};
use super::{BoardConfig, ProjectCtx};

/// Причина `blocked` задачи, чей агент ждёт разрешения владельца: «ждёт решения владельца: <что>».
pub const WAIT_OWNER: &str = "ждёт решения владельца: ";
/// То же, пока запрос у куратора.
pub const WAIT_CURATOR: &str = "ждёт куратора: ";

/// Задача стоит на запросе разрешения: что запрошено. После перезапуска панели процесса CLI, который
/// ждал ответа, нет — `engine::recover` переводит такие задачи в «прервана перезапуском».
pub fn waiting_permit(blocked_reason: &str) -> Option<&str> {
    blocked_reason.strip_prefix(WAIT_OWNER).or_else(|| blocked_reason.strip_prefix(WAIT_CURATOR))
}

/// Кому решать запрос.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Owner,
    /// Куратору проекта; `task` — id задачи агента.
    Curator { task: String },
}

/// Запрос у куратора.
#[derive(Debug, Clone)]
pub struct Pending {
    pub project: String,
    pub task: String,
    pub request: ApprovalRequest,
    pub project_name: String,
    pub since: Instant,
}

/// Куратор решает разрешения агентов этого проекта.
/// Команды агентов решает куратор; при git `ask` публикацию — владелец ([`publishes`]).
pub fn enabled(config: &BoardConfig, _ctx: &ProjectCtx) -> bool {
    config.curator_permits
}

/// Вызов публикует в git: `git … push`, `gh pr create|merge`, `glab mr create|merge` (в любой части цепочки команд).
pub fn publishes(req: &ApprovalRequest) -> bool {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"(?:^|[\s;&|(`$])(?:git(?:\s+-\S+(?:\s+[^-\s;&|]\S*)?)*\s+push|gh\s+pr\s+(?:create|merge)|glab\s+mr\s+(?:create|merge))\b").unwrap()
    });
    req.tool_name == "Bash" && RE.is_match(&req.detail)
}

/// Куда отправить запрос разрешения.
pub fn route(config: &BoardConfig, ctx: Option<&ProjectCtx>, req: &ApprovalRequest) -> Route {
    if !ctx.is_some_and(|c| enabled(config, c)) {
        return Route::Owner;
    }
    if ctx.is_some_and(|c| c.git != GitPolicy::Merge) && publishes(req) {
        return Route::Owner;
    }
    match session::task_of_key(req.task_key.as_deref()) {
        Some(task) => Route::Curator { task: task.to_string() },
        None => Route::Owner,
    }
}

/// Новый запрос разрешения из любой сессии: куратору или владельцу.
pub async fn on_new(desk: &Arc<Desk>, request: ApprovalRequest, project_name: String) {
    // Включённые записи библиотеки и выученные правила проекта — сразу, до маршрута (`permit_library/`).
    if super::permit_library::auto_allow(desk, &request).await {
        return;
    }
    let ctx = super::project_ctx(&desk.config(), &request.project_id);
    let task = session::task_of_key(request.task_key.as_deref()).map(String::from);
    match route(&desk.config().board, ctx.as_ref(), &request) {
        Route::Owner => {
            // Заметку «ждёт владельца» у проектов без маршрута пишет наблюдатель задачи (`watch_task`).
            if let (Some(t), true) = (&task, ctx.as_ref().is_some_and(|c| enabled(&desk.config().board, c))) {
                let what = format!("{WAIT_OWNER}{}", request.what);
                session::set_phase(desk, &request.project_id, t, "blocked", Some(what.clone()));
                curator_note(desk, &request.project_id, t, &what, super::wake::Wake::Act).await;
            }
            crate::approvals::on_new(desk, request, project_name).await;
        }
        Route::Curator { task } => {
            // Очевидная обычная работа в worktree задачи — decision-модель, без куратора (`permit_decide.rs`).
            if super::permit_decide::try_allow(desk, &task, &request).await {
                return;
            }
            let (pid, id) = (request.project_id.clone(), request.request_id.clone());
            let minutes = desk.config().board.permit_timeout.as_secs_f64() / 60.0;
            let note = curator_permit_note(&request, &task, minutes);
            let what = request.what.clone();
            desk.board.permits.lock().unwrap().insert(
                id.clone(),
                Pending { project: pid.clone(), task: task.clone(), request, project_name, since: Instant::now() },
            );
            desk.board.log(&pid, &task, "permit", &format!("разрешение {id} → куратору: {what}"));
            session::set_phase(desk, &pid, &task, "blocked", Some(format!("{WAIT_CURATOR}{what}")));
            session::changed(desk, &pid);
            curator_note(desk, &pid, &task, &note, true).await;
            let (d, timeout) = (desk.clone(), desk.config().board.permit_timeout);
            tokio::spawn(async move {
                tokio::time::sleep(timeout).await;
                let p = d.board.permits.lock().unwrap().remove(&id);
                if let Some(p) = p {
                    escalate(&d, p, &format!("куратор не ответил за {minutes:.0} мин")).await;
                }
            });
        }
    }
}

/// Заметка куратору о запросе: опасное помечено, у вопроса и плана — как ответить.
pub fn curator_permit_note(req: &ApprovalRequest, task: &str, minutes: f64) -> String {
    let (id, tool) = (&req.request_id, &req.tool_name);
    let detail = super::store::clip(&req.detail, 3000);
    let call = format!("answer_permission(task_id: \"{task}\", request_id: \"{id}\", decision: allow | deny | escalate, reason)");
    let how = match tool.as_str() {
        "AskUserQuestion" => format!("Агент спрашивает. Ответь сам: {call} с answers: {{\"<текст вопроса>\": \"<выбранный вариант или свой ответ>\"}} на каждый вопрос; escalate — если решать должен владелец."),
        "ExitPlanMode" => format!("Агент просит одобрить план. Реши сам: {call}; deny с причиной — что поправить."),
        _ if req.dangerous => format!("Реши сам: {call}. allow опасного — только с причиной в reason; сомневаешься — escalate."),
        _ => format!("Реши сам: {call}."),
    };
    let danger = if req.dangerous {
        let why = req.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).unwrap_or(DANGER_KINDS);
        format!("ОПАСНО: {why}\n")
    } else {
        String::new()
    };
    format!("{danger}агент просит разрешение (запрос {id}): {tool}: {detail}\n{how} Не ответишь за {minutes:.0} мин — запрос уйдёт владельцу.")
}

/// Что панель считает опасным — когда CLI не назвал причину.
const DANGER_KINDS: &str = "панель считает вызов опасным (sudo, удаление вне проекта и /tmp, переписывание истории git, ключи и настройки панели, системные пути)";

/// Карточка больше не ждёт (ответил владелец в чате, CLI отозвал запрос, сессия закрылась).
pub fn forget(desk: &Desk, request_id: &str) {
    desk.board.permits.lock().unwrap().remove(request_id);
    super::decisions::settle_elsewhere(desk, &format!("permit:{request_id}"), "ответили в чате или запрос отозван");
}

/// Запрос — владельцу: в «Ждут решения» с уведомлениями.
async fn escalate(desk: &Arc<Desk>, mut p: Pending, why: &str) {
    let what = p.request.what.clone();
    // Владелец видит в уведомлении, почему запрос у него: «куратор отдал владельцу: <причина>».
    p.request.escalated = Some(why.to_string());
    desk.board.log(&p.project, &p.task, "permit", &format!("разрешение {} → владельцу: {why}", p.request.request_id));
    session::set_phase(desk, &p.project, &p.task, "blocked", Some(format!("{WAIT_OWNER}{what}")));
    session::changed(desk, &p.project);
    curator_note(desk, &p.project, &p.task, &format!("запрос {} ({what}) ушёл владельцу: {why}", p.request.request_id), super::wake::Wake::Act).await;
    // Не срочное — в карточку «Нужны решения» вместе с другими вопросами (`decisions.rs`).
    if super::decisions::permit_escalated(desk, &p.task, &p.request, &p.project_name) {
        return;
    }
    crate::approvals::on_new(desk, p.request, p.project_name).await;
}

/// `answer_permission` куратора.
/// `answers` — ответы на вопросы агента (`AskUserQuestion`): текст вопроса → ответ.
pub async fn answer(desk: &Arc<Desk>, pid: &str, task: &str, request_id: &str, decision: &str, reason: &str, answers: Option<BTreeMap<String, String>>) -> anyhow::Result<Value> {
    if !matches!(decision, "allow" | "deny" | "escalate") {
        bail!("decision: allow, deny или escalate");
    }
    let reason = reason.trim();
    let answers = answers.filter(|a| !a.is_empty());
    let p = {
        let mut m = desk.board.permits.lock().unwrap();
        match m.get(request_id) {
            Some(p) if p.project == pid && p.task == task => {
                // Проверки до снятия: запрос остаётся ждать правильного ответа.
                if decision == "allow" && p.request.dangerous && reason.is_empty() {
                    bail!("Запрос {request_id} опасный: allow только с причиной в reason (или escalate владельцу)");
                }
                if decision == "allow" && p.request.tool_name == "AskUserQuestion" && answers.is_none() {
                    bail!("Запрос {request_id} — вопрос агента: allow с answers {{\"<текст вопроса>\": \"<ответ>\"}}");
                }
                m.remove(request_id).expect("есть")
            }
            Some(p) if p.project == pid => bail!("Запрос {request_id} — от задачи {}, а не {task}", p.task),
            _ => {
                let open: Vec<String> = m.values().filter(|p| p.project == pid).map(|p| format!("{} (задача {})", p.request.request_id, p.task)).collect();
                bail!("Запроса {request_id} у тебя нет: уже решён (владельцем или по таймауту) или отозван. Ждут тебя: {}", if open.is_empty() { "ничего".into() } else { open.join(", ") });
            }
        }
    };
    if decision == "escalate" {
        let why = if reason.is_empty() { "куратор отдал владельцу".to_string() } else { format!("куратор отдал владельцу: {reason}") };
        escalate(desk, p, &why).await;
        return Ok(json!({ "ok": true, "decision": "escalate", "note": "Запрос у владельца." }));
    }
    let answer = if decision == "allow" {
        PermissionAnswer::Allow { remember: None, answers: if p.request.tool_name == "AskUserQuestion" { answers } else { None }, mode: None }
    } else {
        PermissionAnswer::Deny { message: Some(if reason.is_empty() { "Куратор отклонил это действие.".into() } else { format!("Куратор отклонил: {reason}") }) }
    };
    desk.claude().answer(&p.request.session_id, request_id, answer).await.map_err(|e| anyhow!("Агент уже не ждёт ответа: {e}"))?;
    super::permit_learn::record(desk, &p, decision == "allow").await;
    desk.board.log(pid, task, "permit", &format!("разрешение {request_id}: куратор — {decision}{}", if reason.is_empty() { String::new() } else { format!(" ({reason})") }));
    session::set_phase(desk, pid, task, "working", None);
    session::changed(desk, pid);
    Ok(json!({ "ok": true, "decision": decision }))
}
