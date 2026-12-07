use super::*;

// ---------- настройки ----------

/// Ключ `bothubUsage` в `desk.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BothubConfig {
    /// Куда пересылать: OpenAI-шлюз BotHub (`BOTHUB_UPSTREAM` главнее).
    pub upstream: String,
    /// Префикс моделей BotHub в CLIProxy (`bothub/`).
    pub model_prefix: String,
    /// Подпись `usage.cost`: единица в документации BotHub не названа.
    pub cost_label: String,
    /// Подпись `usage.bothub.caps`.
    pub caps_label: String,
    /// Добавлять `bothub.includeUsage: true` в тела запросов.
    pub include_usage: bool,
    /// Добавлять `stream_options.include_usage: true` в потоковые `chat/completions`.
    pub stream_usage: bool,
    /// Откуда брать баланс; `None` — не спрашивать.
    pub balance_url: Option<String>,
    /// Порог баланса в капсах (`minBalance`): ниже — BotHub считается исчерпанным ещё до нуля,
    /// ниже двойного — предупреждение на «Лимитах». `None` — только ниже нуля.
    pub min_balance: Option<u64>,
    /// Модель эмбеддингов (`embedModel`): отбор уроков и памяти по смыслу (`crate::embed`).
    pub embed_model: String,
    /// Размерность векторов (`embedDimensions`, параметр `dimensions`); `null` — как у модели.
    pub embed_dimensions: Option<u32>,
    /// Эмбеддинги через BotHub (`embeddings: false` — выключить, всё как без ключа).
    pub embeddings: bool,
}

/// Модель эмбеддингов по умолчанию: дешёвая, многоязычная.
pub const DEFAULT_EMBED_MODEL: &str = "text-embedding-3-small";
/// Размерность по умолчанию: 512 вместо 1536 — кеш втрое меньше, качество почти то же.
pub const DEFAULT_EMBED_DIMENSIONS: u32 = 512;

impl Default for BothubConfig {
    fn default() -> Self {
        BothubConfig {
            upstream: DEFAULT_UPSTREAM.into(),
            model_prefix: "bothub/".into(),
            cost_label: "стоимость BotHub".into(),
            caps_label: "капсы".into(),
            include_usage: true,
            stream_usage: true,
            balance_url: Some(DEFAULT_BALANCE_URL.into()),
            min_balance: None,
            embed_model: DEFAULT_EMBED_MODEL.into(),
            embed_dimensions: Some(DEFAULT_EMBED_DIMENSIONS),
            embeddings: true,
        }
    }
}

impl BothubConfig {
    pub fn from_config(v: &Value, env: &dyn Env) -> BothubConfig {
        let d = BothubConfig::default();
        let s = |key: &str| v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let b = |key: &str, def: bool| v.get(key).and_then(Value::as_bool).unwrap_or(def);
        BothubConfig {
            upstream: env
                .var("BOTHUB_UPSTREAM")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| s("upstream"))
                .unwrap_or(d.upstream)
                .trim_end_matches('/')
                .to_string(),
            model_prefix: s("modelPrefix").unwrap_or(d.model_prefix),
            cost_label: s("costLabel").unwrap_or(d.cost_label),
            caps_label: s("capsLabel").unwrap_or(d.caps_label),
            include_usage: b("includeUsage", true),
            stream_usage: b("streamUsage", true),
            balance_url: match v.get("balanceUrl") {
                Some(Value::Null) => None,
                Some(Value::String(u)) if !u.trim().is_empty() => Some(u.trim().to_string()),
                _ => d.balance_url,
            },
            min_balance: v.get("minBalance").and_then(Value::as_f64).filter(|n| *n > 0.0).map(|n| n.round() as u64),
            embed_model: s("embedModel").unwrap_or(d.embed_model),
            embed_dimensions: match v.get("embedDimensions") {
                Some(Value::Null) => None,
                Some(n) => n.as_u64().filter(|n| *n > 0).map(|n| n as u32).or(d.embed_dimensions),
                None => d.embed_dimensions,
            },
            embeddings: b("embeddings", true),
        }
    }

    /// Модель BotHub по префиксу (без учёта регистра).
    pub fn is_bothub_model(&self, model: Option<&str>) -> bool {
        let p = self.model_prefix.to_lowercase();
        !p.is_empty() && model.is_some_and(|m| m.to_lowercase().starts_with(&p))
    }
}
