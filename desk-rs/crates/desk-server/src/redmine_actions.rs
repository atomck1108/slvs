//! «Сменить статус» (и приоритет) в Redmine — только явным действием владельца.
//!
//! - Кнопки панели (страница задач Redmine, страница задачи доски) пишут сразу: нажал владелец.
//! - Текст (куратор и чат проекта, инструмент `redmine_set_status` и инструменты сборки
//!   [`crate::ext::TOOLS`] через `board/actions.rs`) сам ничего не пишет: готовит карточку владельцу в «Ждут решения»
//!   («Сменить #12351: статус В работе → На проверке — Подтвердить / Отмена»). В Redmine уходит
//!   только по «Подтвердить» или из диалога после «Изменить».
//!
//! Каждая запись — в журнал задач доски с этим номером (вид `redmine`) и в метрики (`Ev::Redmine`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::approvals::{Approval, ApprovalKind, ApprovalState, Claim, DecideReply};
use crate::board::store::Task;
use crate::Desk;

/// Инструменты текста (куратор и чат проекта).
pub const TOOL_STATUS: &str = "redmine_set_status";
pub const TOOLS: [&str; 1] = [TOOL_STATUS];

pub(crate) fn issue_arg(v: Option<&Value>) -> anyhow::Result<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
    .filter(|n| *n > 0)
    .ok_or_else(|| anyhow!("Нужен номер задачи Redmine (issue)"))
}

pub(crate) fn redmine_of<'a>(desk: &'a Desk, pid: &str) -> anyhow::Result<crate::desk::RedmineRef<'a>> {
    desk.redmine_for(pid).ok_or_else(|| anyhow!("У проекта {pid} Redmine выключен"))
}

// ---------- запись ----------

/// Сменить статус и/или приоритет (владелец нажал кнопку или «Подтвердить»).
pub async fn set_status(desk: &Desk, pid: &str, issue: i64, status_id: Option<i64>, priority_id: Option<i64>, notes: Option<&str>, by: &str) -> anyhow::Result<Value> {
    let r = redmine_of(desk, pid)?;
    let (from, to) = r.update_issue(issue, status_id, priority_id, notes).await?;
    let mut parts = Vec::new();
    if from.current.id != to.current.id {
        parts.push(format!("статус {} → {}", from.current.name, to.current.name));
    }
    let pname = |p: &Option<crate::redmine::write::Priority>| p.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "—".into());
    if from.priority.as_ref().map(|p| p.id) != to.priority.as_ref().map(|p| p.id) {
        parts.push(format!("приоритет {} → {}", pname(&from.priority), pname(&to.priority)));
    }
    let what = format!("#{issue}: {}", parts.join(", "));
    record(desk, pid, issue, "status", &format!("{what} — {}", who_label(by)));
    Ok(json!({ "ok": true, "from": from.current, "to": to.current, "priorityFrom": from.priority, "priorityTo": to.priority, "text": what }))
}

pub(crate) fn who_label(by: &str) -> &'static str {
    match by {
        "phone" => "владелец, на телефоне",
        "pc" => "владелец, на ПК",
        "card" => "владелец подтвердил карточку",
        _ => "владелец",
    }
}

/// Задачи доски с этим номером Redmine: доска проекта и доска задач Redmine (если она у другого проекта).
pub fn linked_tasks(desk: &Desk, pid: &str, issue: i64) -> Vec<(String, Task)> {
    let mut pids = vec![pid.to_string()];
    if desk.config().redmine_project().is_some_and(|p| p.id == pid) {
        let b = crate::redmine_board::board_pid(&desk.config()).to_string();
        if b != pid {
            pids.push(b);
        }
    }
    let mut out = Vec::new();
    for p in pids {
        if !crate::board::native(&desk.config(), &p) {
            continue;
        }
        for t in desk.board.get(&p).tasks.iter().filter(|t| t.redmine == Some(issue)).cloned() {
            out.push((p.clone(), t));
        }
    }
    out
}

/// Запись в Redmine — в журнал задач доски (`redmine`) и в метрики.
pub(crate) fn record(desk: &Desk, pid: &str, issue: i64, action: &str, text: &str) {
    tracing::info!("redmine {pid}: {text}");
    for (p, t) in linked_tasks(desk, pid, issue) {
        desk.board.log(&p, &t.id, "redmine", text);
    }
    if crate::board::native(&desk.config(), pid) {
        desk.board.metrics.record(pid, crate::board::metrics::Ev::Redmine { issue, action: action.into(), ext: Default::default() });
    }
}

// ---------- карточки владельцу (текст) ----------

/// Что ждёт подтверждения владельца.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DraftAction {
    #[serde(rename_all = "camelCase")]
    Status {
        issue: i64,
        status_id: Option<i64>,
        from: String,
        to: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        priority_id: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        priority_from: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        priority_to: Option<String>,
        notes: Option<String>,
    },
    /// Действия сборки владельца ([`crate::ext::DraftExt`]).
    #[serde(untagged)]
    Ext(crate::ext::DraftExt),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub project_id: String,
    pub action: DraftAction,
    /// Кто подготовил: куратор или чат проекта.
    pub by: String,
    pub text: String,
}

fn drafts() -> &'static Mutex<HashMap<String, Draft>> {
    static D: OnceLock<Mutex<HashMap<String, Draft>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

pub fn draft(id: &str) -> Option<Draft> {
    drafts().lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

fn take_draft(id: &str) -> Option<Draft> {
    drafts().lock().unwrap_or_else(|e| e.into_inner()).remove(id)
}

/// Маршрут к диалогу: страница задач Redmine (первый проект с Redmine) или проект.
fn card_url(desk: &Desk, pid: &str, issue: i64, card: &str) -> String {
    if issue > 0 && desk.config().redmine_project().is_some_and(|p| p.id == pid) {
        format!("#/tasks/{issue}?redmineDraft={card}")
    } else {
        format!("#/p/{pid}?redmineDraft={card}")
    }
}

pub(crate) fn add_card(desk: &Arc<Desk>, pid: &str, issue: i64, by: &str, action: DraftAction, text: String) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!("redmine-{pid}-{issue}-{}-{}", crate::util::now_millis(), SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    drafts().lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Draft { id: id.clone(), project_id: pid.into(), action, by: by.into(), text: text.clone() });
    let project_name = crate::board::budget::project_name(desk, pid);
    let req = crate::claude_api::ApprovalRequest {
        request_id: id.clone(),
        session_id: String::new(),
        project_id: pid.into(),
        task_key: (issue > 0).then(|| issue.to_string()),
        session_title: if issue > 0 { format!("Redmine #{issue} · предлагает {by}") } else { format!("Redmine · предлагает {by}") },
        tool_name: "Redmine".into(),
        what: text,
        url: card_url(desk, pid, issue, &id),
        tag: format!("redmine:{pid}:{issue}"),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, project_name);
    a.kind = ApprovalKind::Redmine;
    a.url = req.url.clone();
    a.agent = String::new();
    if let Some(a) = desk.approvals.add(a) {
        let d = desk.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { d.push.send_json(&crate::approvals::push_new_payload(&a), None).await });
        }
    }
    id
}

/// Найти по id или названию (без учёта регистра).
pub(crate) fn pick<'a, T>(list: &'a [T], want: &Value, id: impl Fn(&T) -> i64, name: impl Fn(&T) -> &str) -> Option<&'a T> {
    match want {
        Value::Number(n) => list.iter().find(|x| Some(id(x)) == n.as_i64()),
        Value::String(s) => {
            let s = s.trim();
            list.iter().find(|x| name(x).to_lowercase() == s.to_lowercase() || s.parse::<i64>().ok() == Some(id(x)))
        }
        _ => None,
    }
}

/// Текст: подготовить смену статуса и/или приоритета (id или название из разрешённых).
pub async fn prepare_status(desk: &Arc<Desk>, pid: &str, a: &Value, by: &str) -> anyhow::Result<Value> {
    let r = redmine_of(desk, pid)?;
    let issue = issue_arg(a.get("issue").or(a.get("issue_id")))?;
    let allowed = r.allowed_statuses(issue).await?;
    let want_status = a.get("status").or(a.get("status_id")).filter(|v| !v.is_null() && v.as_str() != Some(""));
    let want_priority = a.get("priority").or(a.get("priority_id")).filter(|v| !v.is_null() && v.as_str() != Some(""));
    if want_status.is_none() && want_priority.is_none() {
        bail!("Нужен статус или приоритет (status / priority: id или название)");
    }
    let target = match want_status {
        Some(w) => Some(pick(&allowed.statuses, w, |s| s.id, |s| &s.name).cloned().ok_or_else(|| {
            anyhow!("Из «{}» задачу #{issue} можно перевести только в: {}", allowed.current.name, allowed.statuses.iter().map(|s| format!("«{}»", s.name)).collect::<Vec<_>>().join(", "))
        })?),
        None => None,
    };
    let prio = match want_priority {
        Some(w) => {
            let list = r.priorities().await?;
            Some(pick(&list, w, |p| p.id, |p| &p.name).cloned().ok_or_else(|| anyhow!("Нет такого приоритета; есть: {}", list.iter().map(|p| format!("«{}»", p.name)).collect::<Vec<_>>().join(", ")))?)
        }
        None => None,
    };
    let notes = crate::ext::status_notes(a);
    let cur_prio = allowed.priority.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "—".into());
    let mut what = Vec::new();
    if let Some(t) = &target {
        what.push(format!("статус {} → {}", allowed.current.name, t.name));
    }
    if let Some(p) = &prio {
        what.push(format!("приоритет {cur_prio} → {}", p.name));
    }
    let text = format!("Сменить #{issue}: {}{}", what.join(", "), notes.as_deref().map(|n| format!(" (комментарий: {})", crate::board::store::clip(n, 200))).unwrap_or_default());
    let action = DraftAction::Status {
        issue,
        status_id: target.as_ref().map(|t| t.id),
        from: allowed.current.name.clone(),
        to: target.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| allowed.current.name.clone()),
        priority_id: prio.as_ref().map(|p| p.id),
        priority_from: prio.as_ref().map(|_| cur_prio.clone()),
        priority_to: prio.as_ref().map(|p| p.name.clone()),
        notes,
    };
    let card = add_card(desk, pid, issue, by, action, text.clone());
    Ok(json!({ "ok": true, "card": card, "posted": false, "text": format!("Владельцу ушла карточка «{text} — Подтвердить / Отмена». В Redmine ничего не меняется, пока он не подтвердит.") }))
}

/// Ответ на карточку: allow — записать как подготовлено, deny — отменить.
pub async fn decide_card(desk: &Arc<Desk>, card: &str, allow: bool, by: &str) -> Option<DecideReply> {
    let a = desk.approvals.get(card)?;
    if a.state != ApprovalState::Pending {
        return Some(a.reply_of(true));
    }
    let Some(d) = take_draft(card) else {
        let _ = desk.approvals.resolve(card, ApprovalState::Expired, by);
        return desk.approvals.get(card).map(|a| a.reply_of(false));
    };
    if !allow {
        if let Claim::Won(a) = desk.approvals.resolve(card, ApprovalState::Denied, by) {
            crate::approvals::push_resolved(desk, a);
        }
        return desk.approvals.get(card).map(|a| a.reply_of(false));
    }
    let r = match d.action.clone() {
        DraftAction::Status { issue, status_id, priority_id, notes, .. } => set_status(desk, &d.project_id, issue, status_id, priority_id, notes.as_deref(), "card").await,
        DraftAction::Ext(e) => crate::ext::decide_draft(desk, &d.project_id, e).await,
    };
    match r {
        Ok(_) => {
            if let Claim::Won(a) = desk.approvals.resolve(card, ApprovalState::Allowed, by) {
                crate::approvals::push_resolved(desk, a);
            }
        }
        Err(e) => {
            // Карточка остаётся: Redmine отказал — владелец увидит причину и поправит в «Изменить».
            tracing::warn!("redmine {card}: {e:#}");
            drafts().lock().unwrap_or_else(|e| e.into_inner()).insert(card.to_string(), d);
            let mut reply = desk.approvals.get(card)?.reply_of(false);
            reply.ok = false;
            reply.error = Some(format!("{e:#}"));
            return Some(reply);
        }
    }
    desk.approvals.get(card).map(|a| a.reply_of(false))
}

/// Диалог «Изменить» записал сам: карточку закрыть.
pub(crate) fn close_card(desk: &Arc<Desk>, card: Option<&str>, by: &str) {
    if let Some(card) = card.filter(|c| !c.is_empty()) {
        take_draft(card);
        if let Claim::Won(a) = desk.approvals.resolve(card, ApprovalState::Allowed, by) {
            crate::approvals::push_resolved(desk, a);
        }
    }
}

/// Инструменты текста (куратор и чат проекта с Redmine).
pub fn tools() -> Vec<Value> {
    let mut list = vec![
        json!({
            "name": TOOL_STATUS,
            "description": "Prepare a Redmine issue status and/or priority change (does not change it): the owner gets a card «Сменить #задача: статус A → B, приоритет X → Y — Подтвердить / Отмена». status — name or id from the allowed transitions, priority — name («Высокий») or id; at least one is required.",
            "inputSchema": { "type": "object", "properties": {
                "issue": { "type": "integer", "description": "Redmine issue number" },
                "status": { "type": "string", "description": "new status: name («На проверке») or id" },
                "priority": { "type": "string", "description": "new priority: name («Высокий») or id" }
            }, "required": ["issue"] }
        }),
    ];
    crate::ext::redmine_tools(&mut list);
    list
}

pub fn is_tool(name: &str) -> bool {
    TOOLS.contains(&name)
}

// ---------- HTTP ----------

pub(crate) fn bad(e: anyhow::Error) -> ApiError {
    let text = format!("{e:#}");
    let code = if text.contains("Redmine выключен") { 404 } else if text.contains("не ответил") || text.contains("Нет связи") { 502 } else { 400 };
    ApiError::new(code, text)
}

fn body(bytes: &Bytes) -> Result<Value, ApiError> {
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(bytes).map_err(|e| ApiError::new(400, format!("Тело запроса — JSON: {e}")))
}

/// `GET /api/p/:pid/redmine/issues/:id/statuses`.
async fn route_statuses(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, i64)>) -> Result<Response, ApiError> {
    let r = redmine_of(&desk, &pid).map_err(bad)?;
    let allowed = r.allowed_statuses(id).await.map_err(bad)?;
    // Приоритеты — справочник; не прочитался — статус всё равно можно сменить.
    let (priorities, priorities_error) = match r.priorities().await {
        Ok(l) => (l, None),
        Err(e) => (vec![], Some(format!("{e:#}"))),
    };
    let mut v = serde_json::to_value(allowed).map_err(|e| bad(e.into()))?;
    v["priorities"] = json!(priorities);
    v["prioritiesError"] = json!(priorities_error);
    Ok(Json(v).into_response())
}

/// `POST /api/p/:pid/redmine/issues/:id/status {statusId?, priorityId?, draft?}` — кнопка владельца.
async fn route_status(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, i64)>, bytes: Bytes) -> Result<Response, ApiError> {
    let v = body(&bytes)?;
    let status = v.get("statusId").and_then(Value::as_i64);
    let priority = v.get("priorityId").and_then(Value::as_i64);
    if status.is_none() && priority.is_none() {
        return Err(ApiError::new(400, "Нужен statusId или priorityId"));
    }
    let notes = crate::ext::status_notes(&v);
    let r = set_status(&desk, &pid, id, status, priority, notes.as_deref(), "ui").await.map_err(bad)?;
    close_card(&desk, v.get("draft").and_then(Value::as_str), "ui");
    Ok(Json(r).into_response())
}

/// `GET /api/redmine/drafts/:id` — что подготовил куратор или чат (для «Изменить»).
async fn route_draft(UrlPath(id): UrlPath<String>) -> Result<Response, ApiError> {
    draft(&id).map(|d| Json(d).into_response()).ok_or_else(|| ApiError::new(404, "Карточка уже решена или панель перезапускалась"))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/redmine/issues/{id}/statuses", get(route_statuses))
        .route("/api/p/{pid}/redmine/issues/{id}/status", post(route_status))
        .route("/api/redmine/drafts/{id}", get(route_draft))
}

#[cfg(test)]
mod tests;
