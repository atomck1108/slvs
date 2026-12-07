//! Библиотека разрешений: заранее известные шаблоны вызовов, которые владелец разрешает проекту галочкой.
//!
//! Библиотека общая для всех проектов (и новых тоже): встроенные записи ([`seeded`]) — из того, что панель
//! разрешает уже сейчас (правила «в рамках проекта» `desk_claude::autonomy`, пресет git `merge`, инструменты
//! агентов задач доски, `allow` из `~/.claude/settings.json` и `.claude/settings*.json` проектов, «Разрешать
//! всегда» из чата), плюс разумный набор сверху. Свои записи владелец добавляет на странице настроек; они
//! лежат в `projects.json` → `permissionLibrary.custom`, скрытые встроенные — в `permissionLibrary.hidden`.
//!
//! У проекта (`projects.json` → запись проекта → `permissions`):
//! `{ "allow": [id записей], "learned": ["Bash(cargo test:*)"], "suggestAfter": 3 }`. `learned` — правила,
//! принятые из предложений «Разрешать всегда: …?» (`permit_learn.rs`).
//!
//! Применение ([`auto_allow`]): запрос разрешения любой сессии проекта, совпавший с включённой записью или
//! выученным правилом, разрешается сразу, до маршрута к куратору или владельцу, и пишется в журнал задачи
//! с видом `permit-rule`. Опасное (`ApprovalRequest::dangerous`, вердикт `Danger` автономии) так не
//! разрешается никогда; публикация (`git push`, PR/MR) — только записью вида «публикация», включённой явно
//! (массовое включение её не трогает). Настройки читаются при каждом запросе: перезапуск не нужен.
//! Записи-инструменты без путей (`WebSearch`, `WebFetch(domain:…)`, `mcp__…`) ещё и уходят в `allowedTools`
//! новых сессий; команды Bash и пути — только здесь, где проверяется опасность.

use serde::{Deserialize, Serialize};

/// Ключи хранилища, которые действуют на лету.
pub const LIVE_TOP: &str = "permissionLibrary";
pub const LIVE_PROJECT: &str = "permissions";
pub const DEFAULT_SUGGEST_AFTER: u64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Read,
    Write,
    Delete,
    Publish,
    Network,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub category: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    pub pattern: String,
    pub description: String,
    pub risk: Risk,
    /// Откуда запись: `slvs`, `autonomy`, `git-merge`, `task`, файл настроек, `custom`, `куратор`.
    pub source: String,
}

mod apply;
mod edit;
mod library;
mod pattern;
mod routes;
mod scope;
mod seeded;
mod store;
mod view;

pub use apply::{auto_allow, enabled_patterns, extend_allowed, is_danger, scope_of};
pub use edit::{bulk, remove_or_hide, save_custom, save_project};
pub use library::{library, obsolete, settings_allow, OBSOLETE_PREFIXES};
pub use pattern::{canonical, parse, Pat};
pub use routes::routes;
pub use scope::{bash_paths_inside, covers, Scope};
pub use seeded::{seeded, CATEGORIES, CAT_BUILD, CAT_DANGER, CAT_DB, CAT_DOCKER, CAT_FILES, CAT_GH, CAT_GIT, CAT_GLAB, CAT_MCP, CAT_NET, CAT_PKG, CAT_PUBLISH, CAT_READ, CAT_WEB};
pub use store::{add_learned, project_perms, update_store, ProjectPerms};
pub use view::{chat_rules, forget_chat_rule, view};

#[cfg(test)]
mod tests;
