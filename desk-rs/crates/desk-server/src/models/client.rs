use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use serde::Deserialize;
use serde_json::Value;

use super::accounts::{merge, AuthFile};
use super::parse::parse_models;
use super::{ModelsInfo, RawModel};
use crate::cliproxy::{cliproxy_target, management_key};
use crate::config::{Env, ModelOption};
use crate::util::TtlCache;

/// Сколько учёток спрашивать о моделях (каждая — отдельный запрос).
const MAX_ACCOUNTS: usize = 40;

pub struct Models {
    cache: TtlCache<ModelsInfo>,
    http: reqwest::Client,
}

impl Default for Models {
    fn default() -> Self {
        Self::new()
    }
}

async fn get_json(http: &reqwest::Client, url: String, key: &str) -> anyhow::Result<Value> {
    let res = http.get(url).bearer_auth(key).timeout(Duration::from_secs(5)).send().await?;
    let status = res.status();
    if !status.is_success() {
        anyhow::bail!("CLIProxy ответил {}", status.as_u16());
    }
    Ok(res.json().await?)
}

/// Учётки и модели каждой из них. Ошибка — управляющий API недоступен (это не мешает списку).
async fn accounts(http: &reqwest::Client, base: &str, key: &str) -> anyhow::Result<Vec<(AuthFile, Vec<RawModel>)>> {
    let data = get_json(http, format!("{base}/v0/management/auth-files"), key).await?;
    let files: Vec<AuthFile> = data
        .get("files")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|f| AuthFile::deserialize(f).ok()).collect())
        .unwrap_or_default();
    let files: Vec<AuthFile> = files.into_iter().filter(|f| f.key().is_some()).take(MAX_ACCOUNTS).collect();
    let lists = join_all(files.iter().map(|f| {
        let mut url = reqwest::Url::parse(&format!("{base}/v0/management/auth-files/models")).expect("url");
        url.query_pairs_mut().append_pair("name", &f.key().unwrap_or_default());
        get_json(http, url.to_string(), key)
    }))
    .await;
    Ok(files
        .into_iter()
        .zip(lists)
        .map(|(f, r)| (f, r.map(|v| parse_models(&v)).unwrap_or_default()))
        .collect())
}

/// Модели изображений шлюза (`image: true` у провайдера) с префиксом и без: `bothub/gpt-image-2.5`
/// и `gpt-image-2.5`. В списке моделей чата им не место — на `/v1/chat/completions` они не отвечают.
pub(super) fn image_ids(v: &Value) -> HashSet<String> {
    let providers = crate::cliproxy_admin::mgmt::parse_providers(v);
    let bare = providers.iter().flat_map(|p| p.models.iter().filter(|m| m.is_image()).map(|m| m.alias.clone().unwrap_or_else(|| m.name.clone())));
    crate::cliproxy_admin::mgmt::image_models(&providers).into_iter().chain(bare).collect()
}

async fn image_models(http: &reqwest::Client, base: &str, key: &str) -> HashSet<String> {
    get_json(http, format!("{base}/v0/management/openai-compatibility"), key).await.map(|v| image_ids(&v)).unwrap_or_default()
}

impl Models {
    pub fn new() -> Models {
        Models { cache: TtlCache::new(Duration::from_secs(60)), http: reqwest::Client::new() }
    }

    /// Список без `default_model` (его подставляет маршрут по проекту).
    pub async fn get(&self, env: Arc<dyn Env + Send + Sync>, extra: Vec<ModelOption>, fresh: bool) -> anyhow::Result<ModelsInfo> {
        let http = self.http.clone();
        self.cache
            .get(
                "models",
                || async move {
                    let target = match cliproxy_target(&*env) {
                        Ok(t) => t,
                        Err(e) => return Ok(fallback(&extra, format!("{e:#}"))),
                    };
                    let proxy = get_json(&http, format!("{}/v1/models", target.base_url), &target.token).await;
                    let (enriched, images) = match management_key(&*env) {
                        Some(key) => {
                            let (a, i) = tokio::join!(accounts(&http, &target.base_url, &key), image_models(&http, &target.base_url, &key));
                            (a.ok(), i)
                        }
                        None => (None, Default::default()),
                    };
                    let accounts = enriched.unwrap_or_default();
                    match proxy {
                        Ok(v) => {
                            let mut raw = parse_models(&v);
                            raw.retain(|m| !images.contains(&m.id));
                            Ok(ModelsInfo { ok: true, error: None, default_model: None, models: merge(&raw, &accounts, &extra) })
                        }
                        Err(e) if !accounts.is_empty() => Ok(ModelsInfo {
                            ok: true,
                            error: Some(format!("/v1/models: {e:#}")),
                            default_model: None,
                            models: merge(&[], &accounts, &extra),
                        }),
                        Err(e) => Ok(fallback(&extra, format!("CLIProxy недоступен: {e:#}"))),
                    }
                },
                fresh,
            )
            .await
    }
}

/// CLIProxy не ответил: только модели из конфига (их задал владелец), причина — в `error`.
pub(super) fn fallback(extra: &[ModelOption], error: String) -> ModelsInfo {
    ModelsInfo { ok: false, error: Some(error), default_model: None, models: merge(&[], &[], extra) }
}
