use super::*;

// ---------- конфиг ----------

/// `web` в `desk.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConfig {
    /// `web.enabled` (по умолчанию да): подключать MCP «web» всем сессиям.
    pub enabled: bool,
    /// `web.search.provider`: `auto` (по умолчанию), `duckduckgo`, `brave`, `tavily`, `exa`, `searxng`, `off`.
    pub provider: String,
    /// `web.search.searxngUrl` (или `SEARXNG_URL` в env-файле).
    pub searxng_url: Option<String>,
    /// `web.disableBuiltinSearchForNonAnthropic` (по умолчанию да): моделям не из подписки Claude
    /// встроенный `WebSearch` запрещён, чтобы они не тратили на него ходы.
    pub disable_builtin_search_for_non_anthropic: bool,
    /// `web.fetch.respectRobots` (по умолчанию да): `fetch_url` не читает то, что robots.txt запрещает.
    pub respect_robots: bool,
    /// `web.fetch.maxChars`: сколько символов страницы отдавать по умолчанию.
    pub max_chars: usize,
}

impl Default for WebConfig {
    fn default() -> Self {
        WebConfig::from_config(&Value::Null)
    }
}

impl WebConfig {
    pub fn from_config(v: &Value) -> WebConfig {
        let b = |v: &Value, d: bool| v.as_bool().unwrap_or(d);
        WebConfig {
            enabled: b(&v["enabled"], true),
            provider: v["search"]["provider"].as_str().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| "auto".into()),
            searxng_url: v["search"]["searxngUrl"].as_str().map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()),
            disable_builtin_search_for_non_anthropic: b(&v["disableBuiltinSearchForNonAnthropic"], true),
            respect_robots: b(&v["fetch"]["respectRobots"], true),
            max_chars: v["fetch"]["maxChars"].as_u64().map(|n| (n as usize).clamp(1000, MAX_CHARS_LIMIT)).unwrap_or(20_000),
        }
    }
}
