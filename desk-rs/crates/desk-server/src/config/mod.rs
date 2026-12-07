//! Настройки панели — порт `config.ts`.
//!
//! Слои по порядку, каждый перекрывает предыдущий: `desk.config.json` (рядом с панелью; если его
//! нет — встроенный в бинарник), `desk.config.local.json` рядом с ним, `DATA_DIR/desk.config.json`.
//! Переменные окружения перекрывают конфиг. Пути с `~` раскрываются.

/// Встроенный базовый слой: `workspaCE/desk.config.json` на момент сборки.
pub const EMBEDDED_CONFIG: &str = include_str!("../../../../../workspaCE/desk.config.json");
/// Основной слой чистой установки (упакованное приложение без истории): без чужих проектов, путей и адресов.
pub const CLEAN_CONFIG: &str = include_str!("../../clean.config.json");

mod build;
mod env;
mod helpers;
mod layers;
mod paths;
mod project;
mod types;

pub use build::*;
pub use env::*;
pub use helpers::*;
pub use layers::*;
pub use paths::*;
pub use project::*;
pub use types::*;

#[cfg(test)]
pub(crate) mod tests;
