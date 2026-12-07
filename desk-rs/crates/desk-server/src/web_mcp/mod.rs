//! MCP «web»: поиск в интернете и чтение страниц для всех сессий панели и любой модели.
//!
//! Встроенный `WebSearch` Claude Code — серверный инструмент Anthropic: через CLIProxy у моделей
//! не из подписки Claude он не работает, а `WebFetch` пересказывает страницу моделью. Этот сервер
//! отдаёт сам desk-server (`POST /mcp/web`, Streamable HTTP, ответы обычным JSON, только с 127.0.0.1
//! и с токеном из `DATA_DIR/mcp/web.json`, файл 0600). Инструменты:
//! - `web_search(query, count, freshness?)` — поиск у провайдера из `web.search.provider`;
//! - `fetch_url(url, max_chars, start_index?, raw?)` — страница → markdown (`dom_query`, MIT).
//!
//! Провайдеры: DuckDuckGo (без ключа), Brave Search API, Tavily, Exa (ключи), свой SearXNG (URL).
//! Ключи — в `DATA_DIR/web-mcp.env` (0600, шаблон создаётся один раз и не перезаписывается) или в
//! окружении панели; файл читается при каждом поиске, перезапуск не нужен. Ключи остаются в
//! desk-server: в `--mcp-config`, API и логах их нет.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use serde_json::{json, Value};

const PROTOCOL: &str = "2025-06-18";
/// Имя сервера в `--mcp-config`: инструменты приходят как `mcp__web__…`.
pub const SERVER: &str = "web";
pub const TOOLS: [&str; 2] = ["mcp__web__web_search", "mcp__web__fetch_url"];
/// Больше этого со страницы не читаем.
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_CHARS_LIMIT: usize = 100_000;
const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
const FETCH_UA: &str = "Mozilla/5.0 (compatible; SLVS-web/1.0; +https://github.com/)";
/// Токен в `User-agent` robots.txt.
const ROBOTS_TOKEN: &str = "slvs";
const KEY_NAMES: [&str; 4] = ["BRAVE_API_KEY", "TAVILY_API_KEY", "EXA_API_KEY", "SEARXNG_URL"];

mod config;
mod fetch;
mod net;
mod page;
mod parse;
mod provider;
mod robots;
mod rpc;
mod search;
mod service;

pub use self::config::*;
use self::net::*;
pub use self::page::*;
pub use self::parse::*;
pub use self::provider::*;
pub use self::robots::*;
pub use self::rpc::*;
pub use self::service::*;

#[cfg(test)]
mod tests;
