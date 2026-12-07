//! Что сессиям нужно от панели: конфиг проекта.

use async_trait::async_trait;

use crate::setup::ClaudeSetup;

#[async_trait]
pub trait ClaudeHost: Send + Sync + 'static {
    /// `claudeSetup(projectId, { coordinator })`: рабочая папка, доп. папки, промпт, инструменты.
    fn claude_setup(&self, project_id: &str, coordinator: bool) -> anyhow::Result<ClaudeSetup>;
}
