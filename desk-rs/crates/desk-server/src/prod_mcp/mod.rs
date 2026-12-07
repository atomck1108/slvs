//! MCP прода проекта (`prodMcp: true`): ClickHouse, Postgres и Grafana прода, только чтение.
//!
//! Откуда берутся (по порядку):
//! 1. **Импорт из настроек Cursor и Claude**: `.cursor/mcp.json` в папках проекта и его репозиториях (все серверы),
//!    `~/.cursor/mcp.json` (серверы проекта; остальные предлагаются в окне «MCP»), `~/.claude.json` (общие
//!    `mcpServers` и `projects[путь].mcpServers`), `.mcp.json` в папках проекта, конфиг Claude Desktop.
//!    Определение приводится к формату Claude Code (`cursor.rs`: подстановки `${env:…}`, `${workspaceFolder}`,
//!    лишние ключи убираются), команда — полный путь (из меню KDE `PATH` урезан), в `env` — `PATH` входной
//!    оболочки; всё в `DATA_DIR/mcp/<id>-prod.json` (0600). Если сервер умеет «только чтение» и оно не включено,
//!    добавляется флаг или переменная; настроенное владельцем не убирается. Файлы-источники поменялись
//!    (mtime) — импорт заново при следующем обращении.
//! 2. **Запасной путь** для того, чего не нашлось: учётные данные в `DATA_DIR/<id>-prod-mcp.env` (0600),
//!    сервер запускает обёртка `DATA_DIR/mcp/prod-mcp-run.sh`, поэтому секреты не попадают ни в JSON, ни в аргументы.
//!
//! Файл передаётся `--mcp-config` только сессиям проекта с MCP прода (`app::session_setup`). `~/.claude.json` правится
//! только по кнопке «Убрать из общего конфига Claude» и только с копией `~/.claude.json.bak-<время>`.
//!
//! Значения секретов не логируются и не уходят в API: наружу — только имена серверов и переменных.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub mod cursor;
mod fallback;
mod handle;
mod harden;
mod paths;
pub mod probe;
mod scan;
mod sync;
mod types;

pub use self::handle::*;
pub use self::paths::*;
pub use self::scan::*;
pub use self::sync::*;
pub use self::types::*;
use self::fallback::*;
use self::harden::*;

#[cfg(test)]
mod tests;
