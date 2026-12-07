//! Расход BotHub: прослойка между CLIProxy и OpenAI-шлюзом BotHub.
//!
//! CLIProxy переводит запросы Claude Code в OpenAI Chat Completions и отправляет их в BotHub.
//! Поля расхода из ответа BotHub (`usage.cost`, `usage.bothub.caps`) при переводе обратно в
//! Anthropic Messages теряются, поэтому панель видит у таких ходов `$0`. Прослойка
//! `ANY /relay/bothub/v1/*` (только локальный вход 127.0.0.1) пересылает запрос в BotHub как есть,
//! добавляет в JSON-тело `"bothub": {"includeUsage": true}` и читает `usage` из ответа (тело или
//! последний чанк SSE), не меняя то, что получает клиент. Каждый запрос пишется строкой в
//! `DATA_DIR/usage/bothub-YYYY-MM.jsonl`.
//!
//! К какой сессии панели относится запрос: CLIProxy может передать заголовок Claude Code
//! `X-Claude-Code-Session-Id` (`headers` провайдера в `config.yaml`, значение с `$`). Без него —
//! единственная сессия с моделью `bothub/*`, которая сейчас выполняет ход; иначе проект таких
//! сессий; иначе «не определено».

use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, FixedOffset, Offset, Utc};
use futures::stream::BoxStream;
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{AppState, Remote};
use crate::claude_api::{SessionState, SessionStatus, TaskFilter};
use crate::config::Env;
use crate::projects::list_projects;
use crate::types::DeskEvent;
use crate::util::{iso_now, Bus};

pub const DEFAULT_UPSTREAM: &str = "https://openai.bothub.chat/v1";
/// Профиль пользователя BotHub (`GET /auth/me` в swagger): `subscription.balance` в капсах.
pub const DEFAULT_BALANCE_URL: &str = "https://bothub.chat/api/v2/auth/me";
/// Путь прослойки на локальном входе.
pub const RELAY_PATH: &str = "/relay/bothub/v1";
/// Заголовок Claude Code с id сессии; CLIProxy пересылает его, если так настроен провайдер.
pub const SESSION_HEADER: &str = "x-claude-code-session-id";

/// Тело ответа без SSE копится для разбора не больше этого (дальше — только пересылка).
const MAX_SNIFF_BODY: usize = 32 * 1024 * 1024;
/// Строка SSE длиннее этого не разбирается.
const MAX_SSE_LINE: usize = 8 * 1024 * 1024;
/// Сколько дней держать записи в памяти (страница «Лимиты» показывает 30).
const KEEP_DAYS: i64 = 32;

mod config;
mod record;
mod request;
mod store;
mod summary;
mod service;
mod routes;

pub use config::*;
pub use record::*;
pub use request::*;
pub use store::*;
pub use summary::*;
pub use service::*;
pub use routes::*;

#[cfg(test)]
mod tests;
