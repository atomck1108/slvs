use serde_json::{json, Value};

use super::model::{Approval, ApprovalKind, ApprovalState};

/// Push о новом запросе: кнопки «Разрешить» / «Отклонить» (у вопроса и плана — только «Открыть»).
pub fn push_new_payload(a: &Approval) -> Value {
    let actions = match a.kind {
        // «Разрешать всегда» — последней: телефон показывает первые две кнопки, «Отклонить» не теряется.
        ApprovalKind::Tool if a.can_remember && !a.danger => {
            json!([{ "action": "allow", "title": "Разрешить" }, { "action": "deny", "title": "Отклонить" }, { "action": "allow_always", "title": "Разрешать всегда" }])
        }
        ApprovalKind::Tool => json!([{ "action": "allow", "title": "Разрешить" }, { "action": "deny", "title": "Отклонить" }]),
        ApprovalKind::Budget => json!([{ "action": "allow", "title": "Продолжить" }, { "action": "deny", "title": "Остановить" }]),
        ApprovalKind::Redmine => json!([{ "action": "allow", "title": "Подтвердить" }, { "action": "deny", "title": "Отмена" }]),
        // Значения вводят только в форме панели: «Открыть» и отказ.
        ApprovalKind::Secret => json!([{ "action": "open", "title": "Открыть" }, { "action": "deny", "title": "Отклонить" }]),
        // Карточка правила: «Разрешать всегда» — правило в проект, «Не предлагать» — шаблон больше не предлагается.
        ApprovalKind::Rule => json!([{ "action": "allow", "title": "Разрешать всегда" }, { "action": "deny", "title": "Не предлагать" }]),
        _ => json!([{ "action": "open", "title": "Открыть" }]),
    };
    json!({
        "type": "approval",
        "id": a.id,
        "title": a.title(),
        "body": a.body(),
        "url": a.url,
        "tag": a.tag(),
        "kind": a.kind,
        "actions": actions,
        "requireInteraction": true,
    })
}

/// Подпись «кто решил» по-русски.
pub fn by_label(by: Option<&str>) -> &'static str {
    match by {
        Some("pc") => "на ПК",
        Some("phone") => "на телефоне",
        Some("ui") => "в панели",
        Some("chat") => "в чате",
        Some("telegram") => "в Telegram",
        _ => "",
    }
}

/// Push «решено»: service worker закрывает уведомление `approval-<id>`.
pub fn push_resolved_payload(a: &Approval) -> Value {
    let what = match a.state {
        ApprovalState::Allowed => "Разрешено",
        ApprovalState::Denied => "Отклонено",
        ApprovalState::Answered => "Отвечено",
        ApprovalState::Expired => "Больше не ждёт",
        ApprovalState::Pending => "Ждёт",
    };
    let by = by_label(a.by.as_deref());
    json!({
        "type": "approval-resolved",
        "id": a.id,
        "tag": a.tag(),
        "state": a.state,
        "by": a.by,
        "title": if by.is_empty() { what.to_string() } else { format!("{what} {by}") },
        "body": a.summary.chars().take(120).collect::<String>(),
        "url": a.url,
    })
}

