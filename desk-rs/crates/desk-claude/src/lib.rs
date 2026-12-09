//! Сессии Claude Code для S.L.V.S. на Rust — замена `workspaCE/server/claude.ts`,
//! `claude-store.ts` и `permission-rules.ts` (на `@anthropic-ai/claude-agent-sdk`).
//!
//! Крейт сам запускает `claude --input-format stream-json --output-format stream-json` и говорит с ним
//! управляющим протоколом SDK: `initialize` (хук PreToolUse изоляции agtx, текст к системному промпту),
//! `can_use_tool` (карточки разрешений), `hook_callback`, `set_permission_mode`, `interrupt`.
//! Типы в [`types`] сериализуются ровно в JSON `workspaCE/shared/types.ts`.
//!
//! Вход — [`SessionManager`]: создать/продолжить сессию, отправить сообщение с вложениями,
//! подписаться на события (`tokio::sync::broadcast`), ответить на разрешение, сменить режим,
//! прервать, закрыть, закрыть простаивающие, история, сохранённые сессии.

/// Сборка владельца (`src/private`, в публичный архив не входит) или публичный набор (`ext.rs`).
#[cfg(slvs_private)]
#[path = "private/mod.rs"]
pub mod ext;
#[cfg(not(slvs_private))]
pub mod ext;
pub mod autonomy;
pub mod cgroup;
pub mod classifier;
pub mod command;
pub mod digest;
pub mod cliproxy;
pub mod history;
#[cfg(windows)]
pub mod job;
pub mod injected;
pub mod host;
pub mod manager;
pub mod mem;
pub mod model_env;
pub mod oversize;
pub mod exhaustion;
pub mod failover;
pub mod hard_deny;
pub mod loop_guard;
pub mod process;
pub mod protocol;
pub mod rules;
pub mod session;
pub mod session_log;
pub mod shell_env;
pub mod setup;
mod shell;
mod shell_vars;
pub mod store;
pub mod transcript;
pub mod turn_error;
pub mod types;
pub mod uploads;
pub mod usage;
pub mod util;
pub mod watchdog;

pub use host::ClaudeHost;
pub use manager::{default_data_dir, find_claude, CreateSession, ManagerConfig, SessionManager, IDLE_CLOSE_AFTER};
pub use session::{DeskSession, EnvSource, Launch, UserInput};
pub use setup::ClaudeSetup;
pub use types::*;
