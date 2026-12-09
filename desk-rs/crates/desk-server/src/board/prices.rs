//! Цены моделей и общие настройки учёта расходов (страница «Настройки» → «Цены моделей»).
//!
//! Файл `DATA_DIR/cost-settings.json` (нет файла — цены по умолчанию):
//! - `prices`: цены за 1 млн токенов в $ — вход, выход, чтение кэша, запись кэша; `model` — id модели или
//!   шаблон со `*` (`*sonnet*` — семейство). `source` — откуда цена: `anthropic` (прайс Anthropic),
//!   `owner` (вписал владелец);
//! - `defaultPrice`: цена неизвестной модели (`null` — у неё нет цены, расход «—»);
//! - `usdRub`: курс для показа в рублях (`null` — только $);
//! - `cache`: порог предупреждения «кэш промптов почти не работает» (`threshold` 0..1, `minTurns`, `window`);
//! - `digest`: ежедневный отчёт владельцу (`enabled`, `time` «ЧЧ:ММ» по местному времени).
//!
//! Стоимость хода считается при сводке ([`price_recs`]), а не при записи: правка цены сразу меняет и
//! историю. Настоящая стоимость, записанная в момент хода (BotHub `usage.cost`), остаётся как есть и
//! помечается «точно»; остальное — «оценка» по таблице (или, если цены нет, — оценка Claude Code).

use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::metrics::{Ev, Rec, Turn};
use crate::app::{ApiError, AppState};

pub const FILE: &str = "cost-settings.json";
/// Откуда цена: прайс Anthropic (ноябрь 2026), вписал владелец.
pub const SRC_ANTHROPIC: &str = "anthropic";
pub const SRC_OWNER: &str = "owner";

/// Цена модели за 1 млн токенов, $.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Price {
    /// id модели или шаблон со `*`.
    pub model: String,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Price {
    pub fn cost(&self, t: &Turn) -> f64 {
        (t.input as f64 * self.input + t.output as f64 * self.output + t.cache_read as f64 * self.cache_read + t.cache_write as f64 * self.cache_write) / 1e6
    }

    /// Экономия кэша промптов на ходе, $: вход без кэша минус вход с кэшем —
    /// `cache_read × (вход − чтение кэша) − cache_write × (запись кэша − вход)`. Отрицательна, если
    /// запись в кэш так и не окупилась чтением.
    pub fn cache_saving(&self, t: &Turn) -> f64 {
        (t.cache_read as f64 * (self.input - self.cache_read) - t.cache_write as f64 * (self.cache_write - self.input)) / 1e6
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CacheCfg {
    /// Доля чтения из кэша ниже этого — предупреждение.
    pub threshold: f64,
    /// Не раньше стольких ходов сессии.
    pub min_turns: usize,
    /// По скольким последним ходам считать.
    pub window: usize,
}

impl Default for CacheCfg {
    fn default() -> Self {
        CacheCfg { threshold: 0.5, min_turns: 5, window: 10 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DigestCfg {
    pub enabled: bool,
    /// «ЧЧ:ММ», местное время.
    pub time: String,
}

impl Default for DigestCfg {
    fn default() -> Self {
        DigestCfg { enabled: true, time: "09:00".into() }
    }
}

impl DigestCfg {
    /// (часы, минуты); кривое значение — 09:00.
    pub fn hm(&self) -> (u32, u32) {
        let mut it = self.time.trim().split(':').map(|x| x.trim().parse::<u32>().ok());
        match (it.next().flatten(), it.next().flatten()) {
            (Some(h), Some(m)) if h < 24 && m < 60 => (h, m),
            (Some(h), None) if h < 24 => (h, 0),
            _ => (9, 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CostSettings {
    pub prices: Vec<Price>,
    pub default_price: Option<Price>,
    pub usd_rub: Option<f64>,
    pub cache: CacheCfg,
    pub digest: DigestCfg,
}

impl Default for CostSettings {
    fn default() -> Self {
        CostSettings { prices: seed_prices(), default_price: None, usd_rub: None, cache: CacheCfg::default(), digest: DigestCfg::default() }
    }
}

fn p(model: &str, input: f64, output: f64, cache_read: f64, note: &str) -> Price {
    // Запись в кэш на 5 минут — 1,25 × вход (Claude Code пишет кэш на 5 минут).
    Price { model: model.into(), input, output, cache_read, cache_write: input * 1.25, source: SRC_ANTHROPIC.into(), note: note.into() }
}

/// Цены Anthropic за 1 млн токенов (прайс на ноябрь 2026): точные id и семейства по шаблону.
pub fn seed_prices() -> Vec<Price> {
    vec![
        p("claude-fable-5-2", 8.0, 40.0, 0.20, ""),
        p("claude-mythos-5-2", 8.0, 40.0, 0.20, ""),
        p("claude-fable-5-1", 10.0, 50.0, 0.25, ""),
        p("claude-mythos-5-1", 10.0, 50.0, 0.25, ""),
        p("claude-fable-5", 10.0, 50.0, 1.0, ""),
        p("claude-mythos-5", 10.0, 50.0, 1.0, ""),
        p("claude-opus-5-5", 4.0, 20.0, 0.20, ""),
        p("claude-opus-5", 5.0, 25.0, 0.50, ""),
        p("claude-opus-4-8", 5.0, 25.0, 0.50, ""),
        p("claude-opus-4-7", 5.0, 25.0, 0.50, ""),
        p("claude-opus-4-6", 5.0, 25.0, 0.50, ""),
        p("claude-sonnet-5-5", 2.0, 10.0, 0.10, ""),
        p("claude-sonnet-5", 2.0, 10.0, 0.20, ""),
        p("claude-sonnet-4-6", 3.0, 15.0, 0.30, ""),
        p("claude-haiku-5-5", 0.10, 0.50, 0.01, "до 100K токенов промпта"),
        p("claude-haiku-4-5", 1.0, 5.0, 0.10, ""),
        p("*fable*", 10.0, 50.0, 0.25, "семейство"),
        p("*mythos*", 10.0, 50.0, 0.25, "семейство"),
        p("*opus*", 5.0, 25.0, 0.50, "семейство"),
        p("*sonnet*", 3.0, 15.0, 0.30, "семейство"),
        p("*haiku*", 1.0, 5.0, 0.10, "семейство"),
    ]
}

/// Имя модели для сравнения: без маршрута (`bothub/`, `cursor/`, `anthropic/`), без `[1m]`, даты
/// снимка и регистра, точки — дефисы (`claude-4.7-opus` → `claude-4-7-opus`).
pub fn normalize(model: &str) -> String {
    let m = model.trim().to_lowercase();
    let m = m.split('[').next().unwrap_or("").trim();
    let m = m.rsplit('/').next().unwrap_or(m);
    let mut m = m.replace(['.', '_'], "-");
    if let Some(i) = m.rfind('-') {
        let tail = &m[i + 1..];
        if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) {
            m.truncate(i);
        }
    }
    m
}

/// Шаблон со `*` (любые символы); без `*` — точное совпадение.
pub fn glob(pattern: &str, s: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == s;
    }
    let mut rest = s;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(at) => rest = &rest[at + part.len()..],
                None => return false,
            }
        }
    }
    true
}

/// Как нашлась цена.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Match {
    Exact,
    Family,
    Default,
}

impl CostSettings {
    /// Цена модели: точный id → самый узкий шаблон → цена по умолчанию.
    pub fn resolve(&self, model: &str) -> Option<(&Price, Match)> {
        let m = normalize(model);
        if m.is_empty() {
            return self.default_price.as_ref().map(|p| (p, Match::Default));
        }
        if let Some(p) = self.prices.iter().find(|p| !p.model.contains('*') && normalize(&p.model) == m) {
            return Some((p, Match::Exact));
        }
        let family = self
            .prices
            .iter()
            .filter(|p| p.model.contains('*') && glob(&p.model.trim().to_lowercase(), &m))
            .max_by_key(|p| p.model.chars().filter(|c| *c != '*').count());
        if let Some(p) = family {
            return Some((p, Match::Family));
        }
        self.default_price.as_ref().map(|p| (p, Match::Default))
    }

    /// Стоимость хода: настоящая (точно) → по таблице (оценка) → оценка Claude Code (как была).
    pub fn price_turn(&self, t: &mut Turn) {
        if let Some(c) = t.real_cost {
            t.cost = Some(c);
            t.exact = true;
            return;
        }
        t.exact = false;
        if let Some((p, _)) = self.resolve(&t.model) {
            t.cost = Some(p.cost(t));
        }
    }

    /// Цена хода, как её поставит [`price_turn`](Self::price_turn), без правки хода.
    pub fn turn_cost(&self, t: &Turn) -> Option<f64> {
        t.real_cost.or_else(|| self.resolve(&t.model).map(|(p, _)| p.cost(t))).or(t.cost)
    }

    /// Курс для показа: только разумные значения.
    pub fn rate(&self) -> Option<f64> {
        self.usd_rub.filter(|r| r.is_finite() && *r > 0.0)
    }

    pub fn load(data_dir: &Path) -> CostSettings {
        std::fs::read_to_string(file(data_dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        crate::project_store::write_atomic_private(&file(data_dir), &serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Правка со страницы: цены проверяются (не отрицательные, есть модель).
    pub fn validated(mut self) -> Result<CostSettings, String> {
        let check = |p: &Price| -> Result<(), String> {
            for (n, v) in [("вход", p.input), ("выход", p.output), ("чтение кэша", p.cache_read), ("запись кэша", p.cache_write)] {
                if !v.is_finite() || v < 0.0 {
                    return Err(format!("{}: цена «{n}» должна быть числом ≥ 0", if p.model.is_empty() { "по умолчанию" } else { &p.model }));
                }
            }
            Ok(())
        };
        self.prices.retain(|p| !p.model.trim().is_empty());
        for p in &mut self.prices {
            p.model = p.model.trim().to_string();
            check(p)?;
            if p.source.is_empty() {
                p.source = SRC_OWNER.into();
            }
        }
        if let Some(d) = &mut self.default_price {
            d.model.clear();
            check(d)?;
            if d.source.is_empty() {
                d.source = SRC_OWNER.into();
            }
        }
        self.usd_rub = self.usd_rub.filter(|r| r.is_finite() && *r > 0.0);
        self.cache.threshold = self.cache.threshold.clamp(0.0, 1.0);
        self.cache.min_turns = self.cache.min_turns.clamp(1, 1000);
        self.cache.window = self.cache.window.clamp(1, 1000);
        let (h, m) = self.digest.hm();
        self.digest.time = format!("{h:02}:{m:02}");
        Ok(self)
    }
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Копия журнала со стоимостью ходов по текущим ценам.
pub fn price_recs(s: &CostSettings, recs: &mut [Rec]) {
    for r in recs {
        if let Ev::Turn(t) = &mut r.ev {
            s.price_turn(t);
        }
    }
}

// ---------- HTTP ----------

fn view(s: &CostSettings) -> Value {
    json!({ "settings": s, "seed": seed_prices() })
}

/// `GET /api/cost/settings`
async fn route_get(State(desk): State<AppState>) -> Response {
    Json(view(&desk.board.metrics.cost())).into_response()
}

/// `PUT /api/cost/settings` — настройки целиком.
async fn route_put(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let s: CostSettings = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Настройки не разобрать: {e}")))?;
    let s = s.validated().map_err(|e| ApiError::new(400, e))?;
    s.save(&desk.paths.data_dir).map_err(|e| ApiError::new(500, format!("{e:#}")))?;
    desk.board.metrics.set_cost(s.clone());
    Ok(Json(view(&s)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/cost/settings", get(route_get).put(route_put))
}
