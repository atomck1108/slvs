use super::*;

// ---------- провайдеры ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Duckduckgo,
    Brave,
    Tavily,
    Exa,
    Searxng,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Duckduckgo => "DuckDuckGo",
            Provider::Brave => "Brave Search",
            Provider::Tavily => "Tavily",
            Provider::Exa => "Exa",
            Provider::Searxng => "SearXNG",
        }
    }
    fn key_var(self) -> Option<&'static str> {
        match self {
            Provider::Brave => Some("BRAVE_API_KEY"),
            Provider::Tavily => Some("TAVILY_API_KEY"),
            Provider::Exa => Some("EXA_API_KEY"),
            Provider::Searxng => Some("SEARXNG_URL"),
            Provider::Duckduckgo => None,
        }
    }
    fn parse(s: &str) -> Option<Provider> {
        Some(match s {
            "duckduckgo" | "ddg" => Provider::Duckduckgo,
            "brave" => Provider::Brave,
            "tavily" => Provider::Tavily,
            "exa" => Provider::Exa,
            "searxng" | "searx" => Provider::Searxng,
            _ => return None,
        })
    }
}

/// Ключи: env-файл главнее окружения панели. Значения наружу не уходят.
#[derive(Debug, Clone, Default)]
pub struct Keys(pub(super) HashMap<String, String>);

impl Keys {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
    fn has(&self, p: Provider) -> bool {
        p.key_var().is_none_or(|k| self.get(k).is_some())
    }
}

/// `KEY=value` из env-файла (`export`, кавычки и комментарии допускаются).
pub(super) fn parse_env(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l);
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

/// Какой провайдер ищет и почему не тот, что в конфиге.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub provider: Option<Provider>,
    pub note: Option<String>,
}

/// Выбор провайдера: `auto` — первый с ключом (Brave, Tavily, Exa), потом SearXNG, иначе DuckDuckGo.
/// Провайдер из конфига без ключа — тот же выбор с пометкой, чего не хватает.
pub fn choose(cfg: &WebConfig, keys: &Keys, env_file: &Path) -> Choice {
    let auto = || [Provider::Brave, Provider::Tavily, Provider::Exa, Provider::Searxng].into_iter().find(|p| keys.has(*p)).unwrap_or(Provider::Duckduckgo);
    match cfg.provider.as_str() {
        "off" | "none" => Choice { provider: None, note: Some("Поиск выключен (web.search.provider = off)".into()) },
        "auto" => Choice { provider: Some(auto()), note: None },
        other => match Provider::parse(other) {
            Some(p) if keys.has(p) => Choice { provider: Some(p), note: None },
            Some(p) => {
                let alt = auto();
                Choice {
                    provider: Some(alt),
                    note: Some(format!("{}: нет {} в {} — ищет {}", p.label(), p.key_var().unwrap_or(""), env_file.display(), alt.label())),
                }
            }
            None => Choice { provider: Some(auto()), note: Some(format!("Неизвестный web.search.provider «{other}» — выбран автоматически")) },
        },
    }
}

/// Адреса провайдеров (в тестах — подставной сервер).
#[derive(Debug, Clone)]
pub struct Upstreams {
    pub ddg_html: String,
    pub ddg_lite: String,
    pub brave: String,
    pub tavily: String,
    pub exa: String,
}

impl Default for Upstreams {
    fn default() -> Self {
        Upstreams {
            ddg_html: "https://html.duckduckgo.com/html/".into(),
            ddg_lite: "https://lite.duckduckgo.com/lite/".into(),
            brave: "https://api.search.brave.com/res/v1/web/search".into(),
            tavily: "https://api.tavily.com/search".into(),
            exa: "https://api.exa.ai/search".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Day,
    Week,
    Month,
    Year,
}

impl Freshness {
    pub(super) fn parse(s: &str) -> Option<Freshness> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "day" | "d" | "pd" | "24h" => Freshness::Day,
            "week" | "w" | "pw" => Freshness::Week,
            "month" | "m" | "pm" => Freshness::Month,
            "year" | "y" | "py" => Freshness::Year,
            _ => return None,
        })
    }
    pub(super) fn word(self) -> &'static str {
        match self {
            Freshness::Day => "day",
            Freshness::Week => "week",
            Freshness::Month => "month",
            Freshness::Year => "year",
        }
    }
    pub(super) fn days(self) -> i64 {
        match self {
            Freshness::Day => 1,
            Freshness::Week => 7,
            Freshness::Month => 31,
            Freshness::Year => 365,
        }
    }
}
