use super::model::Approval;
use super::push::{push_new_payload, push_resolved_payload};
use crate::claude_api::{ApprovalRequest, PermissionStatus};

/// Claude ждёт: запрос в реестр и push на телефон (с кнопками или, если выключено, прежний «Claude ждёт»).
pub async fn on_new(desk: &std::sync::Arc<crate::desk::Desk>, request: ApprovalRequest, project_name: String) {
    let task = crate::board::session::task_of_key(request.task_key.as_deref()).and_then(|t| desk.board.task(&request.project_id, t).ok());
    let curator = task.is_none() && desk.claude().session(&request.session_id).is_some_and(|s| s.coordinator);
    let approval = Approval::from_request(&request, project_name).with_origin(task.as_ref(), curator);
    let Some(approval) = desk.approvals.add(approval) else { return };
    if desk.config().approvals.phone {
        desk.push.send_json(&push_new_payload(&approval), None).await;
    } else {
        let title = format!("{} ждёт · {}", approval.agent, approval.project_name);
        let body = format!("{} — {}", request.session_title, request.what);
        desk.push.notify(&crate::types::PushMessage { title, body, url: approval.url.clone(), tag: request.tag }, None, false).await;
    }
}

/// Карточка в сессии больше не ждёт.
pub fn on_session_resolved(desk: &std::sync::Arc<crate::desk::Desk>, request_id: &str, status: PermissionStatus) {
    // Решения через реестр шлют push сами (`decide`), здесь — ответы мимо него и истечение.
    if let Some(a) = desk.approvals.resolved_by_session(request_id, status) {
        push_resolved(desk, a);
    }
}

/// Push «решено»: телефон закрывает уведомление этого запроса.
pub fn push_resolved(desk: &std::sync::Arc<crate::desk::Desk>, a: Approval) {
    if !desk.config().approvals.phone {
        return;
    }
    let d = desk.clone();
    tokio::spawn(async move {
        d.push.send_json(&push_resolved_payload(&a), None).await;
    });
}

