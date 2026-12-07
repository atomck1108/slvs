use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::config::Env;

/// Адрес не задан (ни в проекте, ни в `REDMINE_URL`): запросы отвечают «Не задан адрес Redmine».
pub const DEFAULT_URL: &str = crate::config::DEFAULT_REDMINE_URL;

/// Откуда взяты адрес и ключ (значение ключа наружу не уходит).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedmineSettings {
    pub url: String,
    pub url_source: String,
    #[serde(skip)]
    pub key: Option<String>,
    pub key_source: Option<String>,
    /// Где искали ключ — для подсказки, если его нет.
    pub searched: Vec<String>,
}

/// Что известно для поиска настроек.
#[derive(Clone)]
pub struct SettingsInput {
    /// `redmineUrl` конфига (или `REDMINE_URL` процесса — так было и раньше).
    pub config_url: String,
    /// Ключ из настроек проекта; страница настроек меняет его без перезапуска (общий у копий).
    pub config_key: SharedKey,
    pub config_file: PathBuf,
    /// Искать ключ и адрес и по-старому: `REDMINE_API_KEY`/`REDMINE_URL` (`keys.env`, процесс, оболочка),
    /// MCP-сервер Redmine. Только у проекта, перенесённого из старого конфига: у другого проекта свой Redmine.
    pub env_fallback: bool,
    pub env: Arc<dyn Env + Send + Sync>,
    /// Где искать MCP-сервер Redmine (настройки Cursor и Claude).
    pub mcp: Option<crate::prod_mcp::McpPaths>,
    /// (папка данных, id проекта): ключ, найденный в старых местах, переносится в настройки проекта.
    pub adopt: Option<(PathBuf, String)>,
}

/// Ключ Redmine, общий у копий [`SettingsInput`].
#[derive(Clone, Default)]
pub struct SharedKey(Arc<Mutex<Option<String>>>);

impl From<Option<String>> for SharedKey {
    fn from(k: Option<String>) -> SharedKey {
        SharedKey(Arc::new(Mutex::new(k)))
    }
}

impl SharedKey {
    pub fn get(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    pub fn set(&self, k: Option<String>) {
        *self.0.lock().unwrap() = k;
    }
}

/// Порядок для ключа: конфиг, `keys.env`, процесс, входная оболочка, MCP-сервер Redmine.
/// Адрес: `REDMINE_URL` (`keys.env`, процесс, оболочка), адрес того же MCP-сервера, если ключ оттуда, конфиг.
pub fn resolve_settings(input: &SettingsInput) -> RedmineSettings {
    let home = input.env.home();
    let config_label = format!("{} (redmineApiKey)", crate::env_resolve::tilde(&input.config_file, &home));
    let keys_label = input.env.keys_file().map(|p| crate::env_resolve::tilde(&p, &home)).unwrap_or_else(|| "keys.env".into());
    let mut searched = vec![config_label.clone()];
    if input.env_fallback {
        searched.push(format!("REDMINE_API_KEY в {keys_label}, окружении процесса и входной оболочке"));
    }
    let mut key = input.config_key.get().filter(|k| !k.trim().is_empty()).map(|k| (k.trim().to_string(), config_label));
    if key.is_none() && input.env_fallback {
        key = input.env.var_wait("REDMINE_API_KEY").map(|v| (v, input.env.origin("REDMINE_API_KEY").unwrap_or_default()));
    }
    let mcp = input.mcp.as_ref().filter(|_| input.env_fallback).and_then(crate::prod_mcp::redmine_from_mcp);
    let mut from_mcp = false;
    if key.is_none() && input.env_fallback {
        searched.push("env MCP-сервера Redmine в настройках Cursor и Claude".into());
        if let Some(found) = mcp.as_ref().and_then(|m| m.key.clone()) {
            key = Some(found);
            from_mcp = true;
        }
    }
    let env_url = input.env_fallback.then(|| input.env.var_wait("REDMINE_URL")).flatten().map(|v| (v, input.env.origin("REDMINE_URL").unwrap_or_default()));
    let (url, url_source) = env_url
        .or_else(|| if from_mcp { mcp.as_ref().and_then(|m| m.url.clone()) } else { None })
        .unwrap_or_else(|| {
            let u = if input.config_url.is_empty() { DEFAULT_URL.to_string() } else { input.config_url.clone() };
            (u, "настройки проекта (Redmine)".into())
        });
    RedmineSettings {
        url: url.trim().trim_end_matches('/').to_string(),
        url_source,
        key_source: key.as_ref().map(|(_, s)| s.clone()),
        key: key.map(|(k, _)| k),
        searched,
    }
}

/// Итог «Проверить» на странице задач Redmine.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedmineCheck {
    pub ok: bool,
    /// `no_key | unauthorized | timeout | network | http` или `None`, если всё хорошо.
    pub problem: Option<String>,
    pub message: String,
    pub user: Option<String>,
    pub url: String,
    pub url_source: String,
    pub key_source: Option<String>,
    pub keys_file: Option<String>,
}
