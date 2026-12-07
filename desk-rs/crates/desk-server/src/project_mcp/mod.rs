//! MCP проекта: свои MCP-серверы у каждого проекта, их добавляют владелец (окно «MCP») и куратор
//! (инструменты доски `list_mcp`, `add_mcp`, … — `ops.rs`).
//!
//! Хранение — `DATA_DIR/mcp/projects/<id>.json` (0600): определения в формате Claude Code и ждущие решения
//! изменения куратора; `<id>.meta.json` — без секретов: заметки, «только чтение», итог проверки. Сессии
//! проекта (чаты, куратор, агенты задач) получают `--mcp-config <id>.run.json` (0600): то же, но с
//! подставленными `${env:ИМЯ}` из `keys.env`, окружения процесса и входной оболочки. Другие проекты его
//! не получают. Серверы Bothub из импорта Cursor/Claude (`prod_mcp/`) — тот же список проекта Bothub
//! (вид «из импорта»), их файл MCP прода по-прежнему подключается как раньше.
//!
//! Безопасность: команда — существующая программа (полный путь), без `sh -c` и `python -c` без одобрения
//! владельца, HTTP — только https или localhost, без путей к секретам (`~/.ssh`, `~/.aws`, `keys.env`…).
//! Инструменты нового сервера спрашивают разрешение, пока владелец не отметит их «только чтение»
//! (или их не знают правила известных серверов, как у Bothub).

mod mask;
pub mod ops;
mod run;
mod store;
mod types;
mod validate;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::prod_mcp::cursor;
use crate::config::Env;

pub use mask::{mask_def, refs_of};
pub use types::{Change, ChangeView, Imported, McpConfig, McpList, Op, ProbeSummary, Proposal, RunConfig, ServerMeta, ServerView, VarView};
pub use validate::{is_shell_string, valid_name};

use mask::{map_strings, mask_url, secret_values, str_list, vars_of, walk_strings};
use types::{MetaFile, StoreFile};
use validate::valid_var;

/// Имена серверов панели и CLI: проекту их не занять.
pub const RESERVED: [&str; 5] = ["slvs", "web", "agtx", "claude", "ide"];

pub struct ProjectMcp {
    data_dir: PathBuf,
    home: PathBuf,
    env: Arc<dyn Env + Send + Sync>,
    lock: Mutex<()>,
    /// Проекты, у которых уже ждёт перезапуск куратора.
    pub(crate) restarting: Mutex<HashSet<String>>,
    /// Папки поиска программ (тесты подменяют).
    search: Mutex<Option<Vec<String>>>,
}

pub(crate) fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Запись только для владельца (0600), через временный файл.
pub(crate) use crate::util::write_atomic_private as write_private;

impl ProjectMcp {
    pub fn new(data_dir: &Path, env: Arc<dyn Env + Send + Sync>) -> ProjectMcp {
        ProjectMcp { data_dir: data_dir.to_path_buf(), home: env.home(), env, lock: Mutex::new(()), restarting: Mutex::new(HashSet::new()), search: Mutex::new(None) }
    }

    /// Тесты: свои папки поиска программ.
    pub fn set_search(&self, dirs: Vec<String>) {
        *self.search.lock().unwrap() = Some(dirs);
    }

    pub fn dir(&self) -> PathBuf {
        self.data_dir.join("mcp").join("projects")
    }
    pub fn config_file(&self, pid: &str) -> PathBuf {
        self.dir().join(format!("{}.json", safe(pid)))
    }
    fn meta_file(&self, pid: &str) -> PathBuf {
        self.dir().join(format!("{}.meta.json", safe(pid)))
    }
    pub fn run_file(&self, pid: &str) -> PathBuf {
        self.dir().join(format!("{}.run.json", safe(pid)))
    }
    pub fn keys_file(&self) -> PathBuf {
        self.env.keys_file().unwrap_or_else(|| self.data_dir.join(desk_claude::shell_env::KEYS_FILE_NAME))
    }
}