//! С каким контекстом запускать Claude: [`ClaudeSetup`] собирает desk-server (`projects.rs`),
//! [`CliArgs`] — аргументы `claude`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Что панель передаёт сессии: рабочая папка, доп. папки, текст к системному промпту, инструменты.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSetup {
    pub cwd: String,
    pub additional_directories: Vec<String>,
    pub append: String,
    /// Инструменты без вопроса: чтение доски проекта; координатору — вся доска, чтение и git.
    pub allowed_tools: Vec<String>,
    /// Запрещено всегда: переписывание истории.
    pub disallowed_tools: Vec<String>,
    /// Режим «в рамках проекта — без вопросов» (`crate::autonomy`): папки проекта. Пусто — режим выключен.
    #[serde(default)]
    pub trusted_roots: Vec<String>,
    /// Папки только для чтения без вопроса (основное дерево у агента задачи доски): запись туда спрашивает.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_roots: Vec<String>,
    /// Политика git проекта `merge` (push и `gh pr create` без вопроса); `None` — как `merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_merge: Option<bool>,
    /// Уровень проекта «всё, кроме опасного» (`autonomy: "all"`): сомнительное без карточки, к владельцу — только опасное.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust_doubtful: bool,
    /// `--mcp-config`: файлы с MCP-серверами только для этой сессии (MCP прода проекта: ClickHouse, Postgres, Grafana).
    /// Серверы из настроек Claude Code остаются: `--strict-mcp-config` не ставится.
    #[serde(default)]
    pub mcp_configs: Vec<String>,
    /// `--effort` (доска S.L.V.S.: куратор и агенты задач); `None` — как у CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Запрещено, только когда модель сессии не из подписки Claude (`model_env::is_claude_subscription`):
    /// встроенный `WebSearch` — серверный инструмент Anthropic, через CLIProxy у других моделей не работает.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub non_claude_disallowed_tools: Vec<String>,
    /// Добавочные переменные окружения процесса (куратор и агенты доски: пределы вывода
    /// инструментов и порог сжатия контекста, `board::context`). Заданные владельцем не трогаются.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    /// `--settings <JSON>`: добавочные настройки Claude Code (`bashOutputMaxChars`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<String>,
    /// Пределы ресурсов процесса (агент задачи доски, `cgroup.rs`); `None` — без пределов.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<crate::cgroup::ScopeLimits>,
}

/// Аргументы `claude`, как их собирает SDK (`ProcessTransport.initialize`) для опций панели.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    pub model: Option<String>,
    pub resume: Option<String>,
    pub permission_mode: Option<crate::types::PermissionModeName>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub additional_directories: Vec<PathBuf>,
    /// `--mcp-config=<файл>` на каждый файл.
    pub mcp_configs: Vec<PathBuf>,
    pub effort: Option<String>,
    /// `--settings=<JSON>`.
    pub settings: Option<String>,
}

impl CliArgs {
    pub fn to_args(&self) -> Vec<String> {
        let mut a: Vec<String> =
            ["--output-format", "stream-json", "--verbose", "--input-format", "stream-json"].iter().map(|s| s.to_string()).collect();
        if let Some(m) = &self.model {
            a.push(format!("--model={m}"));
        }
        if let Some(e) = &self.effort {
            a.push(format!("--effort={e}"));
        }
        // canUseTool: разрешения спрашиваются через управляющий протокол.
        a.push("--permission-prompt-tool=stdio".into());
        if let Some(r) = &self.resume {
            a.push(format!("--resume={r}"));
        }
        if !self.allowed_tools.is_empty() {
            a.push(format!("--allowedTools={}", self.allowed_tools.join(",")));
        }
        if !self.disallowed_tools.is_empty() {
            a.push(format!("--disallowedTools={}", self.disallowed_tools.join(",")));
        }
        // Все слои настроек, как у CLI: проектные дают CLAUDE.md, навыки, субагентов и хуки харнеса.
        a.push("--setting-sources=user,project,local".into());
        if let Some(mode) = self.permission_mode {
            a.push(format!("--permission-mode={mode}"));
            if mode == crate::types::PermissionModeName::BypassPermissions {
                a.push("--allow-dangerously-skip-permissions".into());
            }
        }
        a.push("--include-partial-messages".into());
        for dir in &self.additional_directories {
            a.push(format!("--add-dir={}", dir.display()));
        }
        for file in &self.mcp_configs {
            a.push(format!("--mcp-config={}", file.display()));
        }
        if let Some(s) = &self.settings {
            a.push(format!("--settings={s}"));
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_like_sdk() {
        let args = CliArgs {
            model: Some("opus".into()),
            resume: Some("abc".into()),
            permission_mode: Some(crate::types::PermissionModeName::BypassPermissions),
            allowed_tools: vec!["Read".into(), "Bash(git add *)".into()],
            disallowed_tools: vec!["Bash(git reset --hard*)".into()],
            additional_directories: vec!["/a".into()],
            mcp_configs: vec!["/d/mcp/acme-prod.json".into()],
            effort: None,
            settings: None,
        }
        .to_args();
        assert_eq!(
            args,
            vec![
                "--output-format",
                "stream-json",
                "--verbose",
                "--input-format",
                "stream-json",
                "--model=opus",
                "--permission-prompt-tool=stdio",
                "--resume=abc",
                "--allowedTools=Read,Bash(git add *)",
                "--disallowedTools=Bash(git reset --hard*)",
                "--setting-sources=user,project,local",
                "--permission-mode=bypassPermissions",
                "--allow-dangerously-skip-permissions",
                "--include-partial-messages",
                "--add-dir=/a",
                "--mcp-config=/d/mcp/acme-prod.json"
            ]
        );
    }
}
