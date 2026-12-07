//! Разрешения агентов доски у проектов с автопутём: куратор решает первым.
//!
//! Запрос разрешения агента задачи, который правила «в рамках проекта» (`desk_claude::autonomy`)
//! не пропустили сами, но который не опасен, уходит не владельцу, а куратору — заметкой «[доска]» с id запроса и вызовом целиком. Куратор отвечает инструментом
//! `answer_permission` (allow / deny / escalate). Опасное (`ApprovalRequest::dangerous`), вопросы
//! (`AskUserQuestion`), план (`ExitPlanMode`), запросы самого куратора и у проектов с git `ask` публикация
//! (`git push`, `gh pr create/merge`, `glab mr create/merge`) идут владельцу. Проекты различаются только настройками (`git`),
//! особых правил по имени проекта нет. Куратор не ответил за `board.curatorPermitMinutes`
//! (по умолчанию 10) — запрос уходит владельцу («Ждут решения», уведомления ПК и телефона).
//!
//! Пока запрос у куратора, карточка в чате задачи остаётся: владелец может ответить сам, тогда
//! запрос снимается с куратора ([`forget`]).

use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, bail};
use serde_json::{json, Value};

use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::config::GitPolicy;
use crate::Desk;

use super::session::{self, curator_note};
use super::{BoardConfig, ProjectCtx};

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
    if req.dangerous || matches!(req.tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode") {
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
                let what = format!("ждёт решения владельца: {}", request.what);
                session::set_phase(desk, &request.project_id, t, "blocked", Some(what.clone()));
                curator_note(desk, &request.project_id, t, &what, false).await;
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
            let note = format!(
                "агент просит разрешение (запрос {id}): {tool}: {detail}\nРеши сам: answer_permission(task_id: \"{task}\", request_id: \"{id}\", decision: allow | deny | escalate, reason). \
Опасное (sudo, удаление вне проекта, force-push…) сюда не приходит — его решает владелец. Не ответишь за {minutes:.0} мин — запрос уйдёт владельцу.",
                tool = request.tool_name,
                detail = request.detail,
            );
            let what = request.what.clone();
            desk.board.permits.lock().unwrap().insert(
                id.clone(),
                Pending { project: pid.clone(), task: task.clone(), request, project_name, since: Instant::now() },
            );
            desk.board.log(&pid, &task, "permit", &format!("разрешение {id} → куратору: {what}"));
            session::set_phase(desk, &pid, &task, "blocked", Some(format!("ждёт куратора: {what}")));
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
    session::set_phase(desk, &p.project, &p.task, "blocked", Some(format!("ждёт решения владельца: {what}")));
    session::changed(desk, &p.project);
    curator_note(desk, &p.project, &p.task, &format!("запрос {} ({what}) ушёл владельцу: {why}", p.request.request_id), false).await;
    // Не срочное — в карточку «Нужны решения» вместе с другими вопросами (`decisions.rs`).
    if super::decisions::permit_escalated(desk, &p.task, &p.request, &p.project_name) {
        return;
    }
    crate::approvals::on_new(desk, p.request, p.project_name).await;
}

/// `answer_permission` куратора.
pub async fn answer(desk: &Arc<Desk>, pid: &str, task: &str, request_id: &str, decision: &str, reason: &str) -> anyhow::Result<Value> {
    if !matches!(decision, "allow" | "deny" | "escalate") {
        bail!("decision: allow, deny или escalate");
    }
    let p = {
        let mut m = desk.board.permits.lock().unwrap();
        match m.get(request_id) {
            Some(p) if p.project == pid && p.task == task => m.remove(request_id).expect("есть"),
            Some(p) if p.project == pid => bail!("Запрос {request_id} — от задачи {}, а не {task}", p.task),
            _ => {
                let open: Vec<String> = m.values().filter(|p| p.project == pid).map(|p| format!("{} (задача {})", p.request.request_id, p.task)).collect();
                bail!("Запроса {request_id} у тебя нет: уже решён (владельцем или по таймауту) или отозван. Ждут тебя: {}", if open.is_empty() { "ничего".into() } else { open.join(", ") });
            }
        }
    };
    let reason = reason.trim();
    if decision == "escalate" {
        let why = if reason.is_empty() { "куратор отдал владельцу".to_string() } else { format!("куратор отдал владельцу: {reason}") };
        escalate(desk, p, &why).await;
        return Ok(json!({ "ok": true, "decision": "escalate", "note": "Запрос у владельца." }));
    }
    let answer = if decision == "allow" {
        PermissionAnswer::Allow { remember: None, answers: None, mode: None }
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
