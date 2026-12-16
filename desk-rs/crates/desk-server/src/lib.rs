//! Сервер S.L.V.S. на axum: порт `workspaCE/server` с тем же HTTP API, JSON и SSE.

/// Версия S.L.V.S. из тегов `vX.Y.Z` (build.rs): `0.1.5`, между тегами — `0.1.5-3-gabc1234`.
/// Только для показа: самообновление сравнивает коммиты, а не версию.
pub const VERSION: &str = env!("SLVS_VERSION");

/// Сборка владельца (`src/private`, в публичный архив не входит) или публичный набор (`ext.rs`).
#[cfg(slvs_private)]
#[path = "private/mod.rs"]
pub mod ext;
#[cfg(not(slvs_private))]
pub mod ext;
/// Модули сборки на верхнем уровне крейта (`crate::<модуль>`).
#[allow(unused_imports)]
pub use ext::parts::*;
pub mod last_model;
pub mod resume;
pub mod task_models;
pub mod task_progress;
pub mod model_router;
pub mod redmine_board;
pub mod board;
pub mod app;
pub mod approvals;
pub mod prod_mcp;
pub mod bothub_usage;
pub mod bugs;
pub mod busy;
pub mod chats;
pub mod claude_api;
pub mod claude_backend;
pub mod claude_stop;
pub mod claude_stop_desk;
pub mod cliproxy;
pub mod cliproxy_admin;
pub mod clipboard;
pub mod config;
pub mod cursor_usage;
pub mod daylog;
pub mod disk;
pub mod decide;
pub mod embed;
pub mod failover;
pub mod failover_desk;
pub mod diag;
pub mod env_resolve;
pub mod desk;
pub mod devices;
pub mod git;
pub mod github;
pub mod harness;
pub mod i18n;
pub mod limits;
pub mod model_usage;
pub mod models;
pub mod obsidian;
pub mod problems;
pub mod project_mcp;
pub mod project_source;
pub mod project_store;
pub mod project_skills;
pub mod projects;
pub mod provider_health;
pub mod push;
pub mod readiness;
pub mod redmine;
pub mod redmine_brief;
pub mod redmine_actions;
pub mod render_mode;
pub mod security_scan;
pub mod server;
pub mod secret_files;
pub mod shared_files;
pub mod tailscale;
pub mod task_cost;
pub mod task_view;
pub mod tasks;
pub mod tools_setup;
pub mod telegram;
pub mod types;
pub mod update;
pub mod uploads;
pub mod util;
pub mod web_mcp;
pub mod work_sync;
pub mod work_tasks;

pub use desk::Desk;
pub use desk_claude::mem;
pub use server::{attach_claude, desk_from_env, is_desk_running, start_server, RunningServer};
