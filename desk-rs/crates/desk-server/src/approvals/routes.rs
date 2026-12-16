use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::model::{ApprovalKind, ApprovalState, Claim, DecideReply, Decision};
use super::push_resolved;
use super::registry::DecideError;
use crate::app::{AppState, Remote};
use crate::claude_api::PermissionAnswer;

async fn list(State(desk): State<AppState>) -> Response {
    Json(json!({ "approvals": desk.approvals.pending(), "settings": desk.config().approvals })).into_response()
}

#[derive(Deserialize)]
struct DecideBody {
    decision: Decision,
    #[serde(default)]
    by: Option<String>,
}

fn error(status: u16, message: &str) -> Response {
    crate::app::ApiError::new(status, message).into_response()
}

async fn decide_route(State(desk): State<AppState>, Extension(remote): Extension<Remote>, Path(id): Path<String>, body: Bytes) -> Response {
    let Ok(DecideBody { decision, by }) = serde_json::from_slice::<DecideBody>(&body) else {
        return error(400, "Нужно {decision: allow|allow_always|deny}");
    };
    // С входа для телефона — всегда «на телефоне», что бы ни прислал клиент.
    let by = if remote.0 {
        "phone"
    } else {
        by.as_deref().filter(|b| matches!(*b, "pc" | "phone" | "ui")).unwrap_or("ui")
    };
    decide_as(&desk, &id, decision, by.to_string()).await
}

/// Решение по карточке любого вида — то же, что кнопки панели и уведомлений; `by` уже проверен
/// (маршрут выше, Telegram — `"telegram"`).
pub async fn decide_as(desk: &AppState, id: &str, decision: Decision, by: String) -> Response {
    let allow = !matches!(decision, Decision::Deny);
    if let Some(a) = desk.approvals.get(id) {
        match a.kind {
            ApprovalKind::Budget => return card_reply(crate::board::budget::decide_card(desk, id, allow, &by).await),
            ApprovalKind::Redmine => return card_reply(crate::redmine_actions::decide_card(desk, id, allow, &by).await),
            ApprovalKind::Secret if allow && a.state == ApprovalState::Pending => return error(409, "Значения вводят в форме панели"),
            ApprovalKind::Secret => return card_reply(crate::secret_files::decline(desk, id, &by).await),
            ApprovalKind::Report => {
                return match desk.approvals.resolve(id, ApprovalState::Answered, &by) {
                    Claim::Won(a) => {
                        let reply = a.reply_of(false);
                        push_resolved(desk, a);
                        Json(reply).into_response()
                    }
                    Claim::Already(a) => Json(a.reply_of(true)).into_response(),
                    Claim::NotFound => error(404, "Запрос не найден"),
                };
            }
            ApprovalKind::Rule => {
                let reply = crate::board::permit_learn::decide(desk, id, allow, &by);
                if reply.is_some() {
                    push_resolved_by_id(desk, id);
                }
                return card_reply(reply);
            }
            ApprovalKind::Tool => {}
            _ if a.state == ApprovalState::Pending => return error(409, "На вопрос и план отвечают в панели"),
            _ => {}
        }
    }
    match desk.approvals.decide(desk.claude().as_ref(), id, decision.answer(), &by).await {
        Ok(reply) => {
            if !reply.already || reply.state == ApprovalState::Expired {
                push_resolved_by_id(desk, id);
            }
            Json(reply).into_response()
        }
        Err(DecideError::NotFound) => error(404, "Запрос не найден (сервер перезапускался?)"),
    }
}

/// Ответ по карточке с собственным обработчиком: нет такой карточки — 404.
fn card_reply(reply: Option<DecideReply>) -> Response {
    match reply {
        Some(reply) => Json(reply).into_response(),
        None => error(404, "Запрос не найден"),
    }
}

/// Push «решено» по текущему состоянию запроса в реестре.
fn push_resolved_by_id(desk: &std::sync::Arc<crate::desk::Desk>, id: &str) {
    if let Some(a) = desk.approvals.get(id) {
        push_resolved(desk, a);
    }
}

/// Ответы на вопрос агента (`AskUserQuestion`) не из панели (Telegram): вопрос → ответ, как у карточки
/// в чате. Первый ответ доходит до CLI, остальные — `already`.
pub async fn answer_questions(
    desk: &std::sync::Arc<crate::desk::Desk>,
    id: &str,
    answers: std::collections::BTreeMap<String, String>,
    by: &str,
) -> Result<DecideReply, DecideError> {
    let answer = PermissionAnswer::Allow { remember: None, answers: Some(answers), mode: None };
    let reply = desk.approvals.decide(desk.claude().as_ref(), id, answer, by).await?;
    if !reply.already || reply.state == ApprovalState::Expired {
        push_resolved_by_id(desk, id);
    }
    Ok(reply)
}

/// Ответ из карточки в чате: через реестр, чтобы второй ответ (уведомление, другое окно) ничего не сделал.
/// `None` — реестр этот запрос не знает, отвечать как раньше.
pub async fn answer_from_chat(
    desk: &std::sync::Arc<crate::desk::Desk>,
    request_id: &str,
    answer: PermissionAnswer,
) -> Option<Result<DecideReply, DecideError>> {
    desk.approvals.get(request_id)?;
    let reply = desk.approvals.decide(desk.claude().as_ref(), request_id, answer, "chat").await;
    if let Ok(r) = &reply {
        if !r.already {
            push_resolved_by_id(desk, request_id);
        }
    }
    Some(reply)
}

/// `GET /api/approvals`, `POST /api/approvals/:id/decide`.
pub fn routes() -> Router<AppState> {
    Router::new().route("/api/approvals", get(list)).route("/api/approvals/{id}/decide", post(decide_route))
}

