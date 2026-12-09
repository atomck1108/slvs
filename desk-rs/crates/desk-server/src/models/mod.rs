//! Какие модели можно выбрать для сессии: что отдаёт CLIProxy (`/v1/models`), чьи это учётки
//! (управляющий API, `/v0/management/auth-files`) и что добавлено в `claude.models` конфига.
//!
//! Claude Code остаётся оболочкой агента (инструменты, разрешения, MCP); CLIProxy переводит
//! Anthropic Messages API на OpenAI/Codex, Gemini, Qwen и т. д., поэтому `--model gpt-5`
//! работает, если в CLIProxy есть учётка этого провайдера.

mod accounts;
mod client;
mod curate;
pub mod effort;
mod images;
mod list;
mod name;
mod parse;
mod provider;

pub use accounts::{merge, AuthFile};
pub use client::Models;
pub use curate::{curate, curate_cursor, select, Curation, Selection, BOTHUB, CURSOR, CURSOR_LIMIT, ROUTE_LIMIT};
pub use images::{select_images, IMAGE_LIMIT};
pub use list::{model_list, refresh, refresh_after_start, RECHECK_AFTER};
pub use name::{open_chat, pick_open};
pub use parse::parse_models;
pub use provider::{agent_label, family_of, is_claude_subscription, provider_of, route_of};
#[cfg(test)]
pub(crate) mod tests;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    /// Подпись (`display_name` из CLIProxy или `label` из конфига).
    pub label: Option<String>,
    /// Семейство для группировки: `claude`, `openai`, `gemini`, `qwen`, `grok`, `kimi`, `other`.
    pub provider: String,
    /// `owned_by` из CLIProxy как есть.
    pub owned_by: Option<String>,
    /// Учётки CLIProxy, которые обслуживают модель (метка или почта).
    pub accounts: Vec<String>,
    /// Хотя бы одна учётка рабочая (не выключена и не помечена недоступной). Без данных об
    /// учётках — `true`.
    pub available: bool,
    /// Откуда модель: `proxy` (CLIProxy), `config` (`claude.models`).
    pub source: String,
    /// У провайдера кончились деньги или квота (`provider_health.rs`): «BotHub: баланс исчерпан…».
    /// Такая модель недоступна (`available: false`) — маршрутизатор и запасные её не берут.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsInfo {
    /// Список моделей получен от CLIProxy.
    pub ok: bool,
    pub error: Option<String>,
    /// Модель по умолчанию для проекта из запроса (`claude.model` проекта или общий);
    /// `None` — из настроек Claude Code.
    pub default_model: Option<String>,
    pub models: Vec<ModelEntry>,
}

/// Модель из ответа `/v1/models`.
#[derive(Debug, Clone, PartialEq)]
pub struct RawModel {
    pub id: String,
    pub display_name: Option<String>,
    pub owned_by: Option<String>,
}
