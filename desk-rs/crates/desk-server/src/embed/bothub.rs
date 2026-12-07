//! Источник векторов — BotHub: OpenAI-совместимый `POST {base}/embeddings` пачкой текстов.
//! Короткий таймаут; после сбоя [`PAUSE`] запросов нет (сборка промпта не ждёт сеть зря).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use async_trait::async_trait;
use serde_json::{json, Value};

use super::{Embedder, Kind};

/// Ждать ответа не дольше.
pub const TIMEOUT: Duration = Duration::from_secs(6);
/// После сбоя — столько без запросов (всё как без ключа).
pub const PAUSE: Duration = Duration::from_secs(120);
/// Текстов в одном запросе и длина текста.
const CHUNK: usize = 64;
const MAX_CHARS: usize = 2000;

pub struct Bothub {
    pub base_url: String,
    key: String,
    pub model: String,
    pub dimensions: Option<u32>,
    http: reqwest::Client,
    failed_at: Mutex<Option<Instant>>,
}

/// Текст для модели: пробелы схлопнуты, длина ограничена.
pub fn clip(text: &str) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= MAX_CHARS {
        t
    } else {
        t.chars().take(MAX_CHARS).collect()
    }
}

/// Тело запроса `/embeddings`.
pub fn body(model: &str, dimensions: Option<u32>, input: &[String]) -> Value {
    let mut b = json!({ "model": model, "input": input });
    if let Some(d) = dimensions {
        b["dimensions"] = json!(d);
    }
    b
}

/// Векторы из ответа `/embeddings` по `index`, приведённые к единичной длине.
pub fn parse(body: &Value, n: usize) -> anyhow::Result<Vec<Vec<f32>>> {
    let data = body["data"]
        .as_array()
        .ok_or_else(|| anyhow!("в ответе нет data"))?;
    let mut out: Vec<Option<Vec<f32>>> = vec![None; n];
    for (i, d) in data.iter().enumerate() {
        let idx = d["index"].as_u64().map(|x| x as usize).unwrap_or(i);
        let mut v: Vec<f32> = d["embedding"]
            .as_array()
            .ok_or_else(|| anyhow!("в ответе нет embedding"))?
            .iter()
            .map(|x| x.as_f64().unwrap_or(0.0) as f32)
            .collect();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            v.iter_mut().for_each(|x| *x /= norm);
        }
        if idx < n {
            out[idx] = Some(v);
        }
    }
    out.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| anyhow!("модель вернула не все векторы"))
}

impl Bothub {
    pub fn new(
        http: reqwest::Client,
        base_url: &str,
        key: &str,
        model: &str,
        dimensions: Option<u32>,
    ) -> Self {
        Bothub {
            base_url: base_url.trim_end_matches('/').to_string(),
            key: key.to_string(),
            model: model.to_string(),
            dimensions,
            http,
            failed_at: Mutex::new(None),
        }
    }

    /// Тот же адрес, ключ, модель и размерность.
    pub fn same_as(&self, o: &Bothub) -> bool {
        self.base_url == o.base_url
            && self.key == o.key
            && self.model == o.model
            && self.dimensions == o.dimensions
    }

    /// Недавно был сбой — пока не спрашиваем.
    pub fn paused(&self) -> bool {
        self.failed_at
            .lock()
            .map(|f| f.is_some_and(|t| t.elapsed() < PAUSE))
            .unwrap_or(false)
    }

    async fn post(&self, input: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        let n = input.len();
        let url = format!("{}/embeddings", self.base_url);
        let res = self
            .http
            .post(&url)
            .bearer_auth(&self.key)
            .json(&body(&self.model, self.dimensions, &input))
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                anyhow!(
                    "BotHub не ответил: {}",
                    super::redact(&e.to_string(), &self.key)
                )
            })?;
        let status = res.status();
        let v: Value = res
            .json()
            .await
            .context("ответ BotHub /embeddings не JSON")?;
        if !status.is_success() {
            let msg = v["error"]["message"]
                .as_str()
                .or(v["message"].as_str())
                .unwrap_or_default();
            bail!(
                "BotHub /embeddings: HTTP {} — {}",
                status.as_u16(),
                super::redact(&msg.chars().take(200).collect::<String>(), &self.key)
            );
        }
        parse(&v, n)
    }
}

#[async_trait]
impl Embedder for Bothub {
    fn model(&self) -> String {
        match self.dimensions {
            Some(d) => format!("{}@{d}", self.model),
            None => self.model.clone(),
        }
    }

    async fn embed(&self, _kind: Kind, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
        if self.paused() {
            bail!("BotHub недавно не ответил — пауза {} с", PAUSE.as_secs());
        }
        let started = Instant::now();
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(CHUNK) {
            match self.post(chunk.iter().map(|t| clip(t)).collect()).await {
                Ok(v) => out.extend(v),
                Err(e) => {
                    if let Ok(mut f) = self.failed_at.lock() {
                        *f = Some(Instant::now());
                    }
                    super::note(Err(format!("{e:#}")), texts.len(), started.elapsed(), None);
                    return Err(e);
                }
            }
        }
        if let Ok(mut f) = self.failed_at.lock() {
            *f = None;
        }
        super::note(
            Ok(()),
            texts.len(),
            started.elapsed(),
            out.first().map(Vec::len),
        );
        Ok(out)
    }
}
