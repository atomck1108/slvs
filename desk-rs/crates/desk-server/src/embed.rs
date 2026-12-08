//! Эмбеддинги: смысловая близость текстов, чтобы отбирать уроки проекта и памятки по теме,
//! а не всё подряд, и не копить почти одинаковые уроки и фразы.
//!
//! Векторы считает BotHub (`bothub.rs`, решение владельца 04.12): `POST {base}/embeddings`, модель —
//! `bothubUsage.embedModel` (по умолчанию `text-embedding-3-small`, 512 измерений). Ключ и адрес — те
//! же, что у сверки моделей (`cliproxy_admin::bothub_sync::credentials`). Нет ключа, `embeddings: false`,
//! сбой или таймаут — [`get`] и [`vectors`] дают `None`, и вызывающий ведёт себя как раньше: все уроки,
//! повторы по словам, последние сообщения мини-чата. Локальной модели нет.
//!
//! Векторы кешируются в файле рядом с данными ([`Cache`]): ключ — вид запроса и sha256 текста, плюс
//! имя модели. Неизменённый текст не пересчитывается; другой текст (правка, перевод уроков на
//! английский) — другой ключ и новый вектор, старые ключи этого вида выбрасываются.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::extract::State;
use axum::routing::get as get_route;
use axum::{Json, Router};
use base64::Engine as _;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::app::AppState;
use crate::Desk;

pub mod bothub;

/// Почти тот же смысл (урок, фраза касания): косинус не ниже. Для `text-embedding-3-*` пересказ и
/// перевод обычно 0,85–0,95, просто близкие темы — 0,5–0,75 (живой замер на уроках — тест `live`).
pub const SIMILAR: f32 = 0.85;
/// Запрос и документ «по теме»: ниже — шум (у несвязанных пар `text-embedding-3-*` 0,05–0,25).
pub const RELATED: f32 = 0.35;
/// Ключ и адрес BotHub перечитываются не чаще (поиск CLIProxy — заметная работа); нет ключа — чаще.
const REFRESH: Duration = Duration::from_secs(10 * 60);
const REFRESH_NONE: Duration = Duration::from_secs(60);
/// Отбор по смыслу в одном месте (сборка промпта, ответ мини-чата) — не дольше; не успели — как без
/// эмбеддингов.
pub const BUDGET: Duration = Duration::from_secs(8);
/// Поиск ключа не дольше.
const CREDENTIALS_TIMEOUT: Duration = Duration::from_secs(5);

/// Вид текста: свои ключи кеша (запрос, документ, сравнение пары).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Запрос поиска (задача, сообщение хозяина).
    Query,
    /// То, среди чего ищут (урок, старое сообщение, факт).
    Doc,
    /// Сравнение равных (повторы уроков и фраз).
    Same,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Query => "q",
            Kind::Doc => "d",
            Kind::Same => "s",
        }
    }
}

/// Источник векторов. Настоящий — BotHub; в тестах — подделка [`fake::Bag`].
#[async_trait]
pub trait Embedder: Send + Sync {
    /// Имя модели (с размерностью): в кеше, сменилась — векторы пересчитываются.
    fn model(&self) -> String;
    /// Векторы единичной длины, по одному на текст, в том же порядке.
    async fn embed(&self, kind: Kind, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>>;
}

static TEST_OVERRIDE: Lazy<Mutex<HashMap<PathBuf, Arc<dyn Embedder>>>> =
    Lazy::new(Default::default);

/// Подставить источник векторов для папки данных (тесты).
pub fn set_for_tests(data_dir: &Path, e: Arc<dyn Embedder>) {
    TEST_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(data_dir.to_path_buf(), e);
}

struct Resolved {
    at: Instant,
    bothub: Option<Arc<bothub::Bothub>>,
    from: Option<&'static str>,
}

static RESOLVED: Lazy<tokio::sync::Mutex<HashMap<PathBuf, Resolved>>> = Lazy::new(Default::default);

/// Ключ BotHub панели (кешируется на [`REFRESH`]).
async fn resolve(desk: &Desk) -> Option<(Arc<bothub::Bothub>, &'static str)> {
    let cfg = &desk.bothub.config;
    if !cfg.embeddings {
        return None;
    }
    let mut all = RESOLVED.lock().await;
    let fresh = all.get(&desk.paths.data_dir).is_some_and(|r| {
        r.at.elapsed()
            < if r.bothub.is_some() {
                REFRESH
            } else {
                REFRESH_NONE
            }
    });
    if !fresh {
        let creds = tokio::time::timeout(
            CREDENTIALS_TIMEOUT,
            crate::cliproxy_admin::bothub_sync::credentials(desk),
        )
        .await
        .ok()
        .flatten();
        let bothub = creds.as_ref().map(|c| {
            Arc::new(bothub::Bothub::new(
                desk.http.clone(),
                &c.base_url,
                &c.key,
                &cfg.embed_model,
                cfg.embed_dimensions,
            ))
        });
        // Тот же ключ и модель — прежний объект (с его паузой после сбоя).
        let keep = all
            .get(&desk.paths.data_dir)
            .and_then(|r| r.bothub.clone())
            .filter(|old| bothub.as_ref().is_some_and(|b| b.same_as(old)));
        all.insert(
            desk.paths.data_dir.clone(),
            Resolved {
                at: Instant::now(),
                bothub: keep.or(bothub),
                from: creds.map(|c| c.from),
            },
        );
    }
    let r = all.get(&desk.paths.data_dir)?;
    Some((r.bothub.clone()?, r.from.unwrap_or("")))
}

/// Источник векторов: подмена теста или BotHub с ключом панели; нет ключа, выключено настройкой
/// или пауза после сбоя — `None` (поведение без эмбеддингов). Тесты в сеть не ходят никогда.
pub async fn get(desk: &Desk) -> Option<Arc<dyn Embedder>> {
    if let Some(e) = TEST_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&desk.paths.data_dir)
    {
        return Some(e.clone());
    }
    if cfg!(test) {
        return None;
    }
    let (b, _) = resolve(desk).await?;
    if b.paused() {
        return None;
    }
    Some(b as Arc<dyn Embedder>)
}

/// Убрать ключ из текста ошибки.
pub fn redact(text: &str, key: &str) -> String {
    if key.is_empty() {
        text.to_string()
    } else {
        text.replace(key, "***")
    }
}

/// Последние запросы — для карточки в настройках.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub calls: u64,
    pub texts: u64,
    pub last_at: Option<String>,
    pub last_ms: Option<u64>,
    pub last_texts: Option<usize>,
    pub dimensions: Option<usize>,
    pub last_error: Option<String>,
    pub last_error_at: Option<String>,
}

static STATS: Lazy<Mutex<Stats>> = Lazy::new(Default::default);

pub(crate) fn note(res: Result<(), String>, texts: usize, took: Duration, dims: Option<usize>) {
    let Ok(mut s) = STATS.lock() else { return };
    let now = chrono::Utc::now().to_rfc3339();
    match res {
        Ok(()) => {
            s.calls += 1;
            s.texts += texts as u64;
            s.last_at = Some(now);
            s.last_ms = Some(took.as_millis() as u64);
            s.last_texts = Some(texts);
            s.dimensions = dims.or(s.dimensions);
        }
        Err(e) => {
            s.last_error = Some(e);
            s.last_error_at = Some(now);
        }
    }
}

/// Состояние для настроек: есть ли ключ, модель, последние запросы и ошибка (ключ не отдаётся).
pub async fn status(desk: &Desk) -> Value {
    let cfg = &desk.bothub.config;
    let r = if cfg!(test) {
        None
    } else {
        resolve(desk).await
    };
    let stats = STATS.lock().map(|s| s.clone()).unwrap_or_default();
    json!({
        "enabled": cfg.embeddings,
        "key": r.is_some(),
        "from": r.as_ref().map(|(_, f)| *f),
        "host": r.as_ref().map(|(b, _)| host_of(&b.base_url)),
        "paused": r.as_ref().is_some_and(|(b, _)| b.paused()),
        "model": cfg.embed_model,
        "dimensions": cfg.embed_dimensions,
        "stats": stats,
    })
}

/// `GET /api/embed`
async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(status(&desk).await)
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/embed", get_route(route_get))
}

/// Косинус векторов единичной длины.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Номера документов по убыванию близости к запросу, с оценкой.
pub fn rank(query: &[f32], docs: &[Vec<f32>]) -> Vec<(usize, f32)> {
    let mut v: Vec<(usize, f32)> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| (i, cosine(query, d)))
        .collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Ключ кеша: вид и sha256 текста.
pub fn key(kind: Kind, text: &str) -> String {
    let h = Sha256::digest(text.as_bytes());
    format!(
        "{}:{}",
        kind.tag(),
        h.iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

fn encode(v: &[f32]) -> String {
    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode(s: &str) -> Option<Vec<f32>> {
    let b = base64::engine::general_purpose::STANDARD.decode(s).ok()?;
    let (chunks, rest) = b.as_chunks::<4>();
    rest.is_empty().then(|| chunks.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

/// Файл векторов рядом с данными: `{ model, items: { "<вид>:<sha>": base64 f32 } }`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub items: BTreeMap<String, String>,
}

static CACHE_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(Default::default);

impl Cache {
    pub fn load(path: &Path) -> Cache {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::util::write_atomic(path, serde_json::to_string(self).unwrap_or_default())
    }
}

/// Векторы текстов вида `kind` через кеш `cache`: считаются только новые тексты (одной пачкой), ключи
/// этого вида, которых нет среди `texts`, выбрасываются. Нет модели или она не ответила — `None`.
pub async fn vectors(
    e: &dyn Embedder,
    cache: &Path,
    kind: Kind,
    texts: &[String],
) -> Option<Vec<Vec<f32>>> {
    let _g = CACHE_LOCK.lock().await;
    let mut c = Cache::load(cache);
    let model = e.model();
    if c.model != model {
        c = Cache {
            model,
            items: BTreeMap::new(),
        };
    }
    let keys: Vec<String> = texts.iter().map(|t| key(kind, t)).collect();
    let mut missing: Vec<String> = Vec::new();
    let mut missing_keys: Vec<&String> = Vec::new();
    for (t, k) in texts.iter().zip(&keys) {
        if c.items.get(k).and_then(|s| decode(s)).is_none() && !missing_keys.contains(&k) {
            missing.push(t.clone());
            missing_keys.push(k);
        }
    }
    let mut changed = false;
    if !missing.is_empty() {
        match e.embed(kind, &missing).await {
            Ok(v) if v.len() == missing.len() => {
                for (k, v) in missing_keys.iter().zip(v) {
                    c.items.insert((*k).clone(), encode(&v));
                }
                changed = true;
            }
            Ok(v) => {
                tracing::warn!(
                    "эмбеддинги: модель вернула {} векторов вместо {}",
                    v.len(),
                    missing.len()
                );
                return None;
            }
            Err(err) => {
                tracing::warn!("эмбеддинги: {err:#}");
                return None;
            }
        }
    }
    let prefix = format!("{}:", kind.tag());
    let before = c.items.len();
    c.items
        .retain(|k, _| !k.starts_with(&prefix) || keys.contains(k));
    changed |= c.items.len() != before;
    let out: Option<Vec<Vec<f32>>> = keys
        .iter()
        .map(|k| c.items.get(k).and_then(|s| decode(s)))
        .collect();
    if changed {
        if let Err(err) = c.save(cache) {
            tracing::warn!("эмбеддинги: кеш {} не записан: {err}", cache.display());
        }
    }
    out
}

/// Вектор одного текста без кеша (запрос).
pub async fn one(e: &dyn Embedder, kind: Kind, text: &str) -> Option<Vec<f32>> {
    match e.embed(kind, &[text.to_string()]).await {
        Ok(mut v) if v.len() == 1 => v.pop(),
        Ok(_) => None,
        Err(err) => {
            tracing::warn!("эмбеддинги: {err:#}");
            None
        }
    }
}

/// Адрес без пути и учётных данных: `https://user:key@api.x/v1` → `https://api.x`.
fn host_of(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    if scheme.is_empty() {
        host.into()
    } else {
        format!("{scheme}://{host}")
    }
}

/// Подделка для тестов: мешок слов (первые 5 букв слова) в 512 корзинах, единичной длины. Считает,
/// сколько текстов ей дали.
#[cfg(test)]
pub mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Default)]
    pub struct Bag {
        pub calls: AtomicUsize,
        pub texts: AtomicUsize,
    }

    impl Bag {
        pub fn texts(&self) -> usize {
            self.texts.load(Ordering::SeqCst)
        }

        pub fn vector(text: &str) -> Vec<f32> {
            let mut v = vec![0f32; 512];
            for w in text
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.chars().count() > 2)
            {
                let stem: String = w.chars().take(5).collect();
                let h = Sha256::digest(stem.as_bytes());
                v[(u16::from_le_bytes([h[0], h[1]]) as usize) % 512] += 1.0;
            }
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if n > 0.0 {
                v.iter_mut().for_each(|x| *x /= n);
            }
            v
        }
    }

    #[async_trait]
    impl Embedder for Bag {
        fn model(&self) -> String {
            "bag".into()
        }

        async fn embed(&self, _kind: Kind, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.texts.fetch_add(texts.len(), Ordering::SeqCst);
            Ok(texts.iter().map(|t| Bag::vector(t)).collect())
        }
    }

    /// Подделка, которая всегда падает (модель не отвечает).
    pub struct Broken;

    #[async_trait]
    impl Embedder for Broken {
        fn model(&self) -> String {
            "broken".into()
        }

        async fn embed(&self, _kind: Kind, _texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
            anyhow::bail!("модель не отвечает")
        }
    }
}

#[cfg(test)]
mod tests;
