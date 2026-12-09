//! Ворота качества перед слиянием задачи своей доски. Агент сказал «ИТОГ: готово» — панель сама,
//! до слияния: вливает базовую ветку в ветку задачи (конфликт — агенту, пока у него есть контекст),
//! прогоняет проверки проекта в worktree задачи и, если включено, зовёт независимого ревьюера
//! (короткая сессия только на чтение, по возможности на другой модели). Не прошло — задача обратно
//! в Running с хвостом вывода или списком замечаний; несколько возвратов подряд — перезапуск на
//! другой модели; дальше — стоп и сводка куратору.
//!
//! Настройки — у проекта (`quality` в записи хранилища `projects.json`, страница «Настройки проекта»),
//! читаются на каждом прогоне — без перезапуска панели:
//! ```json
//! "quality": {
//!   "checks": [{ "name": "тесты", "command": "cargo test", "timeout": 900, "onlyIf": "desk-rs/**" }],
//!   "presync": true,
//!   "independentReview": { "mode": "off|big|always", "bigLines": 400, "sensitive": ["**/migrations/**"],
//!                          "model": "", "maxTokens": 60000, "timeout": 600 },
//!   "retryOtherModelAfter": 2, "maxReturns": 2, "retryModels": [],
//!   "flakyRetries": 1,
//!   "knownRed": { "server": ["src/old.test.ts"] }
//! }
//! ```
//! У проверки может быть `"repo": "server"` — только для задач этого репозитория. `knownRed` — тесты,
//! красные на базе (`known_red.rs`): упала только на них — проверка прошла.
//! События — в историю задачи (`desk.board.log`) с видами `presync`, `check`, `check-flaky`, `review`, `retry`.
//! Упавшая проверка перезапускается на том же коммите (`flakyRetries`, по умолчанию 1, 0 — нет;
//! таймаут — не больше одного раза): прошла — считается прошедшей и «нестабильной» (`flaky.rs`).
//! Этап ворот лежит у задачи (`gate_resume.rs`) и переживает перезапуск панели.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::claude_api::{ChatItem, CreateSession, OutgoingMessage, PermissionAnswer, PermissionMode, PermissionStatus, SessionEvent, SessionSetup};
use crate::config::GitPolicy;
use crate::Desk;

use super::session::{self, alive, changed};
use super::store::{self, Task};
use super::{engine, gitops, ProjectCtx};

/// Фаза задачи, пока панель прогоняет ворота (на карточке — «проверки»).
pub const CHECKING: &str = "checking";
/// Хвост вывода проверок и замечаний, который уходит агенту.
pub const TAIL_CHARS: usize = 4000;
/// Сколько дифа ревьюер получает в сообщении; больше — сводка и начала файлов, остальное читает сам.
const DIFF_CHARS: usize = 40_000;
const FILE_DIFF_CHARS: usize = 2_500;

mod config;
pub mod known_red;
mod results;
mod checks;
mod review;
mod gate;
mod retry;
mod routes;

pub use config::*;
pub use results::*;
pub use checks::*;
pub use review::*;
pub use gate::*;
pub use retry::*;
pub use routes::*;
