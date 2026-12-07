//! «Ждут решения»: один реестр запросов разрешения из всех сессий Claude.
//!
//! Карточка в чате, уведомление на ПК, push на телефоне и панель «Ждут решения» — один и тот же
//! запрос, его id — id карточки (`ChatItem::Permission.id`). Решение принимает только первый
//! ответ: [`Approvals::claim`] под мьютексом переводит запрос из `pending` в итоговое состояние
//! (compare-and-set), и только он доходит до CLI ([`ClaudeBackend::answer`]). Все следующие
//! ответы получают `{ already: true, state, by, at }` и ни на что не влияют.
//!
//! Откуда приходят изменения:
//! * `approval_new` / `approval_resolved` хоста (`desk.rs`) — события `desk-claude`: карточка
//!   появилась; ответили, CLI отозвал запрос (`control_cancel_request`), сессия закрылась или упала;
//! * `POST /api/approvals/:id/decide` — уведомление на ПК (`by: "pc"`), push на телефоне (`"phone"`),
//!   панель (`"ui"`); с входа для телефона всегда `"phone"`;
//! * `POST /api/claude/sessions/:id/permission/:requestId` — карточка в чате (`"chat"`), через
//!   [`answer_from_chat`].
//!
//! В шину `/api/events` уходят `approval-new` и `approval-resolved`; push на телефон — с кнопками
//! «Разрешить» / «Отклонить» (тег `approval-<id>`) и закрывающий push после решения.

mod config;
mod events;
mod model;
mod push;
mod registry;
mod routes;
#[cfg(test)]
mod tests;

pub use config::{ApprovalsConfig, PcMode};
pub use events::{on_new, on_session_resolved, push_resolved};
pub use model::{clip_words, one_line, session_url, Approval, ApprovalKind, ApprovalState, Claim, DecideReply, Decision};
pub use push::{by_label, push_new_payload, push_resolved_payload};
pub use registry::{Approvals, DecideError};
pub use routes::{answer_from_chat, answer_questions, decide_as, routes};
