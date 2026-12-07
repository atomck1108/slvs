//! REST API Redmine, кэш 60 с — порт `redmine.ts`. Чтение; запись — только явные действия владельца
//! (статус задачи, новая задача, комментарии доски) в [`write`].
//!
//! Ключ — в настройках проекта (страница «Настройки», `project-secrets.json`). Ищется он только при первом
//! запросе и по «Проверить» ([`resolve_settings`]), без повторов по таймеру. У проекта, перенесённого из
//! старого конфига, при пустом ключе один раз смотрятся и старые места (`DATA_DIR/keys.env`, окружение,
//! входная оболочка, env MCP-сервера Redmine из настроек Cursor/Claude); найденный там ключ сразу
//! переносится в настройки проекта, дальше он берётся только оттуда. Наружу уходит только название источника.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::config::{DeskConfig, Env, Paths};
use crate::types::{RedmineIssue, RedmineIssueDetail};
use crate::util::TtlCache;

mod issues;
mod model;
mod req;
mod settings;
pub mod write;
/// Запись сборки владельца (`src/private`, см. `crate::ext`): свои методы `Redmine`.
#[cfg(slvs_private)]
#[path = "../private/redmine_write.rs"]
pub mod ext;

pub use model::stage_of_status;
pub use req::fetch_failed;
pub use settings::{resolve_settings, RedmineCheck, RedmineSettings, SettingsInput, SharedKey, DEFAULT_URL};

use req::{no_key_message, Req, NO_URL};

pub struct Redmine {
    input: SettingsInput,
    /// Найденные настройки и когда искали.
    settings: Mutex<Option<(RedmineSettings, std::time::Instant)>>,
    http: reqwest::Client,
    status_cache: TtlCache<HashMap<String, String>>,
    user_cache: TtlCache<(i64, String)>,
    list_cache: TtlCache<Vec<RedmineIssue>>,
    detail_cache: TtlCache<RedmineIssueDetail>,
}

impl Redmine {
    pub fn new(config: &DeskConfig, paths: &Paths, env: Arc<dyn Env + Send + Sync>, mcp: Option<crate::prod_mcp::McpPaths>) -> Redmine {
        let fallback = config.redmine_project().is_none_or(|p| p.redmine_env_fallback);
        let input = SettingsInput {
            config_url: config.redmine_url.clone(),
            config_key: config.redmine_api_key.clone().into(),
            config_file: if config.from_store { crate::project_store::secrets_file(&paths.data_dir) } else { paths.data_dir.join("desk.config.json") },
            env_fallback: fallback,
            env,
            mcp,
            adopt: config.from_store.then(|| config.redmine_project().map(|p| (paths.data_dir.clone(), p.id.clone()))).flatten(),
        };
        Redmine::with_input(input)
    }

    /// Redmine проекта со своим адресом и ключом (не первого проекта с Redmine).
    pub fn for_project(p: &crate::config::WorkProject, paths: &Paths, env: Arc<dyn Env + Send + Sync>, mcp: Option<crate::prod_mcp::McpPaths>) -> Redmine {
        let input = SettingsInput {
            config_url: p.redmine_url.clone().unwrap_or_else(|| DEFAULT_URL.into()),
            config_key: p.redmine_api_key.as_ref().map(|k| k.0.clone()).into(),
            config_file: crate::project_store::secrets_file(&paths.data_dir),
            env_fallback: p.redmine_env_fallback,
            env,
            mcp,
            adopt: Some((paths.data_dir.clone(), p.id.clone())),
        };
        Redmine::with_input(input)
    }

    /// Новый ключ из страницы настроек: со следующего запроса.
    pub fn set_config_key(&self, key: Option<String>) {
        self.input.config_key.set(key);
        self.reload_settings();
        self.clear_cache();
    }

    pub fn with_input(input: SettingsInput) -> Redmine {
        Redmine {
            input,
            settings: Mutex::new(None),
            http: reqwest::Client::new(),
            status_cache: TtlCache::new(Duration::from_secs(3600)),
            user_cache: TtlCache::new(Duration::from_secs(600)),
            list_cache: TtlCache::new(Duration::from_secs(60)),
            detail_cache: TtlCache::new(Duration::from_secs(60)),
        }
    }

    /// Адрес и ключ: найденные раньше или поиск (в фоне: поиск может ждать входную оболочку). Заново —
    /// только после «Проверить» или смены ключа в настройках ([`Redmine::reload_settings`]), не по таймеру.
    pub async fn settings(&self) -> RedmineSettings {
        if let Some((s, _)) = self.settings.lock().unwrap().clone() {
            return s;
        }
        let input = self.input.clone();
        let s = tokio::task::spawn_blocking(move || resolve_settings(&input)).await.unwrap_or_else(|_| resolve_settings(&self.input));
        self.adopt_key(&s);
        if s.key.is_none() {
            tracing::warn!("redmine: ключ не найден");
        } else {
            tracing::info!("redmine: {} (адрес — {}), ключ — {}", s.url, s.url_source, s.key_source.as_deref().unwrap_or(""));
        }
        *self.settings.lock().unwrap() = Some((s.clone(), std::time::Instant::now()));
        s
    }

    /// Ключ нашёлся не в настройках проекта, а в старом месте — переносим его в настройки проекта
    /// (там его видно как «задан» и меняют на странице), дальше он берётся только оттуда.
    fn adopt_key(&self, s: &RedmineSettings) {
        let (Some(key), Some((data_dir, pid))) = (&s.key, &self.input.adopt) else { return };
        if self.input.config_key.get().is_some_and(|k| !k.trim().is_empty()) {
            return;
        }
        match crate::project_store::set_secret(data_dir, pid, "redmineApiKey", key) {
            Ok(()) => {
                self.input.config_key.set(Some(key.clone()));
                tracing::info!("redmine: ключ из «{}» перенесён в настройки проекта {pid}", s.key_source.as_deref().unwrap_or(""));
            }
            Err(e) => tracing::warn!("redmine: не перенёс ключ в настройки проекта {pid}: {e:#}"),
        }
    }

    async fn req(&self) -> Req {
        let s = self.settings().await;
        Req { url: s.url, key: s.key, key_source: s.key_source, searched: s.searched, http: self.http.clone() }
    }

    /// Забыть найденные настройки: следующий запрос ищет заново (подхватит правку `keys.env`).
    pub fn reload_settings(&self) {
        *self.settings.lock().unwrap() = None;
        self.user_cache.clear();
        self.status_cache.clear();
    }

    /// «Проверить»: входная оболочка заново, поиск настроек, `GET /users/current.json`.
    pub async fn check(&self) -> RedmineCheck {
        let env = self.input.env.clone();
        let _ = tokio::task::spawn_blocking(move || env.refresh_login()).await;
        self.reload_settings();
        self.clear_cache();
        let s = self.settings().await;
        let keys_file = self.input.env.keys_file().map(|p| p.display().to_string());
        let mut check = RedmineCheck {
            ok: false,
            problem: None,
            message: String::new(),
            user: None,
            url: s.url.clone(),
            url_source: s.url_source.clone(),
            key_source: s.key_source.clone(),
            keys_file,
        };
        if s.key.is_none() {
            check.problem = Some("no_key".into());
            check.message = no_key_message(&s.searched);
            return check;
        }
        if s.url.is_empty() {
            check.problem = Some("http".into());
            check.message = NO_URL.into();
            return check;
        }
        match self.current_user().await {
            Ok((_, name)) => {
                check.ok = true;
                check.message = format!("Вошли как {name}");
                check.user = Some(name);
            }
            Err(e) => {
                let text = format!("{e:#}");
                check.problem = Some(
                    if text.contains("отклонил ключ") {
                        "unauthorized"
                    } else if text.contains("не ответил") {
                        "timeout"
                    } else if text.contains("Нет связи") {
                        "network"
                    } else {
                        "http"
                    }
                    .into(),
                );
                check.message = text;
            }
        }
        check
    }

    pub fn clear_cache(&self) {
        self.list_cache.clear();
        self.detail_cache.clear();
    }
}

#[cfg(test)]
mod tests;
