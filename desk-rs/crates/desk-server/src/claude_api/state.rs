// ---------- типы shared/types.ts ----------
//
// Состояние сессии — те же типы, что у `desk_claude` (JSON один и тот же): адаптер отдаёт их
// панели как есть, без перевода.

/// `PermissionModeName`.
pub use desk_claude::PermissionModeName as PermissionMode;
/// `{ name, status }` MCP-сервера сессии.
pub use desk_claude::McpStatus as McpServerStatus;
/// Провайдер без денег или квоты.
pub use desk_claude::exhaustion::ProviderExhausted;
/// `SessionState`, `SessionStatus`, текущий ход и повтор запроса.
pub use desk_claude::{RetryInfo, SessionState, SessionStatus, TurnInfo};
