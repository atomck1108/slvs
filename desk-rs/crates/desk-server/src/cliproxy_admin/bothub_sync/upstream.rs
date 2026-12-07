//! Ответы Bothub и CLIProxy: каталог (модальность), список `/models`, провайдер `bothub`.

use super::*;

/// Модальность модели Bothub по `features` каталога.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Chat,
    Image,
    /// Эмбеддинги, звук, видео, реранкеры.
    Other,
}

/// `TEXT_TO_IMAGE` — картинки (кроме видео и моделей, которым картинка на входе обязательна:
/// `IMAGE_REQUIRED`), `TEXT_TO_TEXT` без видео — чат, остальное — ни то ни другое.
pub fn kind_of(features: &[String]) -> Kind {
    let has = |f: &str| features.iter().any(|x| x == f);
    let video = features.iter().any(|x| x.ends_with("_TO_VIDEO"));
    if has("TEXT_TO_IMAGE") && !video && !has("IMAGE_REQUIRED") {
        Kind::Image
    } else if has("TEXT_TO_TEXT") && !video {
        Kind::Chat
    } else {
        Kind::Other
    }
}

/// Каталог: id → модальность. Модели вложены в `children` групп (`gpt-image` → `gpt-image-2.5`).
pub(super) fn parse_catalog(v: &Value) -> HashMap<String, Kind> {
    fn walk(v: &Value, out: &mut HashMap<String, Kind>) {
        for m in v.as_array().into_iter().flatten() {
            if let (Some(id), Some(f)) = (m.get("id").and_then(Value::as_str), m.get("features").and_then(Value::as_array)) {
                let f: Vec<String> = f.iter().filter_map(|x| x.as_str().map(String::from)).collect();
                out.entry(id.trim().to_string()).or_insert_with(|| kind_of(&f));
            }
            if let Some(c) = m.get("children") {
                walk(c, out);
            }
        }
    }
    let mut out = HashMap::new();
    walk(v.get("data").unwrap_or(v), &mut out);
    out
}

/// Провайдер `bothub` из ответа управляющего API: адрес, префикс, модели и ключ (ключ — только
/// для запроса к Bothub).
pub(super) struct Source {
    pub(super) base_url: String,
    pub(super) prefix: Option<String>,
    pub(super) models: Vec<ProviderModel>,
    pub(super) key: Option<String>,
}

pub(super) fn source(v: &Value) -> Option<Source> {
    let raw = v.get("openai-compatibility")?.as_array()?.iter().find(|p| p.get("name").and_then(Value::as_str) == Some(PROVIDER))?;
    let p = mgmt::parse_providers(&serde_json::json!({ "openai-compatibility": [raw] })).into_iter().next()?;
    let key = raw
        .get("api-key-entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("api-key").and_then(Value::as_str))
        .map(str::trim)
        .find(|k| !k.is_empty())
        .map(String::from);
    Some(Source { base_url: p.base_url, prefix: p.prefix, models: p.models, key })
}

/// Куда за списком: прослойка панели не нужна — прямо к Bothub.
pub(super) fn models_url(base_url: &str, relay_upstream: &str) -> String {
    let base = if base_url.contains(crate::bothub_usage::RELAY_PATH) { relay_upstream } else { base_url };
    format!("{}/models", base.trim_end_matches('/'))
}

/// Модели Bothub: id и `created` (когда модель вышла, если Bothub его отдал).
pub(super) struct Upstream {
    pub(super) ids: Vec<String>,
    pub(super) created: HashMap<String, i64>,
}

pub(super) fn parse_upstream(v: &Value) -> Upstream {
    let ids: Vec<String> = crate::models::parse_models(v).into_iter().map(|m| m.id).collect();
    let created = v
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m.get("id")?.as_str()?.trim().to_string(), m.get("created")?.as_i64().filter(|t| *t > 0)?)))
        .collect();
    Upstream { ids, created }
}

pub(super) async fn fetch(ctx: &Ctx, url: &str, key: &str, secrets: &[String]) -> anyhow::Result<Upstream> {
    let res = ctx.http.get(url).bearer_auth(key).timeout(Duration::from_secs(20)).send().await.map_err(|e| anyhow!("Bothub не отвечает: {}", redact(&e.to_string(), secrets)))?;
    let status = res.status();
    if !status.is_success() {
        bail!("Bothub ответил {} на /models", status.as_u16());
    }
    let v: Value = res.json().await.map_err(|_| anyhow!("ответ Bothub /models не JSON"))?;
    Ok(parse_upstream(&v))
}

/// Каталог Bothub с `features` (большой — несколько МБ).
pub(super) async fn fetch_catalog(ctx: &Ctx, url: &str, key: &str, secrets: &[String]) -> anyhow::Result<HashMap<String, Kind>> {
    let res = ctx.http.get(url).bearer_auth(key).timeout(Duration::from_secs(60)).send().await.map_err(|e| anyhow!("каталог Bothub не отвечает: {}", redact(&e.to_string(), secrets)))?;
    let status = res.status();
    if !status.is_success() {
        bail!("каталог Bothub ответил {}", status.as_u16());
    }
    let v: Value = res.json().await.map_err(|_| anyhow!("ответ каталога Bothub не JSON"))?;
    let out = parse_catalog(&v);
    if out.is_empty() {
        bail!("в каталоге Bothub нет моделей с features");
    }
    Ok(out)
}
