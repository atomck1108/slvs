//! Хранилище настроек проектов: `DATA_DIR/projects.json` (записи проектов) и
//! `DATA_DIR/project-secrets.json` (ключи; 0600, наружу не отдаются).
//!
//! Проекты различаются только настройками: у каждого свои папки, git, автономия, репозитории,
//! Redmine (по желанию, свой адрес и ключ), MCP прода, доска agtx по задачам Redmine, источники задач.
//! Правит их страница «Настройки проекта» в панели, а не файл конфига.
//!
//! При первом старте без хранилища настройки переносятся из прежнего конфига (`desk.config.json`,
//! `desk.config.local.json`, `DATA_DIR/desk.config.json`): главный проект — из ключей верхнего уровня
//! (`git`, `autonomy`, `claude`, `redmineBoard.agtx`, `vault`, `projectHints`, `redmineUrl`, `redmineApiKey`)
//! и его записи в `projects`, остальные — из `projects` как есть. Старые файлы не трогаются; общие
//! ключи панели (порт, волт, модели, удалённый вход…) по-прежнему читаются из них.

mod app_keys;
mod files;
mod migrate;
mod routes;
mod runtime;
mod startup;
mod view;

use app_keys::*;
pub(crate) use app_keys::hidden_placeholder;
pub use files::*;
pub use migrate::*;
pub use routes::*;
pub use runtime::*;
pub use startup::*;
pub(crate) use view::*;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::app::{ApiError, AppState};
use crate::config::{self, DeskConfig, Env, GitPolicy, Paths, StoreInput};
use crate::i18n::Lang;

#[cfg(test)]
mod tests;
