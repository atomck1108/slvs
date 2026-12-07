use super::*;

// ---------- сервис ----------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastSearch {
    pub provider: Option<Provider>,
    pub ok: bool,
    pub at: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebStatus {
    pub enabled: bool,
    /// `web.search.provider` из конфига.
    pub configured: String,
    pub provider: Option<Provider>,
    pub label: String,
    /// Провайдер с ключом (Brave, Tavily, Exa) или свой SearXNG.
    pub keyed: bool,
    pub note: Option<String>,
    /// Какие ключи есть (только имена).
    pub keys: HashMap<String, bool>,
    pub env_file: String,
    pub builtin_disabled_for_non_anthropic: bool,
    pub respect_robots: bool,
    pub last: Option<LastSearch>,
}

pub struct WebMcp {
    pub(super) cfg: WebConfig,
    data_dir: PathBuf,
    /// Ключи из окружения панели (env-файл главнее).
    process_keys: HashMap<String, String>,
    token: String,
    pub upstreams: Upstreams,
    /// Тесты: подставной сервер на 127.0.0.1.
    pub allow_private: bool,
    pub(super) http: reqwest::Client,
    last: Mutex<Option<LastSearch>>,
}

const TEMPLATE: &str = "# Ключи поиска в интернете для MCP «web» S.L.V.S. (0600; файл читается при каждом поиске — перезапуск не нужен).
# Без ключей ищет DuckDuckGo: бесплатно, но без гарантий — он может попросить капчу.
# С ключом поиск надёжнее. Выбор: web.search.provider в desk.config.json (auto — первый ключ отсюда).
#
# Brave Search API: https://api-dashboard.search.brave.com → план Search → API Keys
BRAVE_API_KEY=
# Tavily: https://app.tavily.com → API Keys (tvly-…)
TAVILY_API_KEY=
# Exa: https://dashboard.exa.ai/api-keys
EXA_API_KEY=
# Свой SearXNG (в settings.yml: search.formats включает json), например http://127.0.0.1:8888
SEARXNG_URL=
";

impl WebMcp {
    pub fn new(cfg: WebConfig, data_dir: &Path, env: &dyn crate::config::Env) -> WebMcp {
        let process_keys = KEY_NAMES.iter().filter_map(|k| env.var(k).filter(|v| !v.trim().is_empty()).map(|v| (k.to_string(), v.trim().to_string()))).collect();
        let token = read_token(&data_dir.join("mcp").join("web.json")).unwrap_or_else(|| format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()));
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        WebMcp { cfg, data_dir: data_dir.to_path_buf(), process_keys, token, upstreams: Upstreams::default(), allow_private: false, http, last: Mutex::new(None) }
    }

    pub fn env_file(&self) -> PathBuf {
        self.data_dir.join("web-mcp.env")
    }
    pub fn enabled(&self) -> bool {
        self.cfg.enabled
    }
    pub fn config_file(&self) -> PathBuf {
        self.data_dir.join("mcp").join("web.json")
    }
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Шаблон env-файла: создаётся один раз, существующий не трогается.
    pub fn ensure_template(&self) {
        let path = self.env_file();
        if !path.exists() {
            if let Err(e) = write_private(&path, TEMPLATE) {
                tracing::warn!("web-mcp.env: {e}");
            }
        }
    }

    pub fn keys(&self) -> Keys {
        let mut m = self.process_keys.clone();
        if let Ok(text) = std::fs::read_to_string(self.env_file()) {
            for (k, v) in parse_env(&text) {
                if KEY_NAMES.contains(&k.as_str()) && !v.is_empty() {
                    m.insert(k, v);
                }
            }
        }
        if let Some(u) = &self.cfg.searxng_url {
            m.entry("SEARXNG_URL".into()).or_insert_with(|| u.clone());
        }
        Keys(m)
    }

    pub fn choice(&self) -> Choice {
        choose(&self.cfg, &self.keys(), &self.env_file())
    }

    pub fn status(&self) -> WebStatus {
        self.ensure_template();
        let keys = self.keys();
        let c = self.choice();
        WebStatus {
            enabled: self.cfg.enabled,
            configured: self.cfg.provider.clone(),
            provider: c.provider,
            label: c.provider.map(|p| p.label().to_string()).unwrap_or_else(|| "выключен".into()),
            keyed: c.provider.is_some_and(|p| p != Provider::Duckduckgo),
            note: c.note,
            keys: [("brave", "BRAVE_API_KEY"), ("tavily", "TAVILY_API_KEY"), ("exa", "EXA_API_KEY"), ("searxng", "SEARXNG_URL")]
                .iter()
                .map(|(id, k)| (id.to_string(), keys.get(k).is_some()))
                .collect(),
            env_file: self.env_file().to_string_lossy().into_owned(),
            builtin_disabled_for_non_anthropic: self.cfg.disable_builtin_search_for_non_anthropic,
            respect_robots: self.cfg.respect_robots,
            last: self.last.lock().unwrap().clone(),
        }
    }

    /// `DATA_DIR/mcp/web.json` (0600) с адресом и токеном; переписывается, только если изменился.
    pub fn write_config(&self, base_url: &str) -> anyhow::Result<String> {
        let path = self.config_file();
        let body = json!({
            "mcpServers": { SERVER: { "type": "http", "url": format!("{base_url}/mcp/web"), "headers": { "Authorization": format!("Bearer {}", self.token) } } }
        })
        .to_string();
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
            write_private(&path, &body)?;
        }
        Ok(path.to_string_lossy().into_owned())
    }

    /// Дополняет настройку любой сессии: `--mcp-config`, инструменты без карточки, строка в промпт,
    /// запрет встроенного `WebSearch` для моделей не из подписки Claude.
    pub fn apply(&self, setup: &mut crate::claude_api::SessionSetup, base_url: &str) {
        if !self.cfg.enabled {
            return;
        }
        self.ensure_template();
        let file = match self.write_config(base_url) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("MCP web: не записать {}: {e:#}", self.config_file().display());
                return;
            }
        };
        if !setup.mcp_configs.contains(&file) {
            setup.mcp_configs.push(file);
        }
        for t in TOOLS {
            if !setup.allowed_tools.iter().any(|a| a == t) {
                setup.allowed_tools.push(t.into());
            }
        }
        if self.cfg.disable_builtin_search_for_non_anthropic && !setup.non_claude_disallowed_tools.iter().any(|t| t == "WebSearch") {
            setup.non_claude_disallowed_tools.push("WebSearch".into());
        }
        let line = "Web search: mcp__web__web_search (query → links with descriptions); reading a page: mcp__web__fetch_url (page → markdown). The built-in WebSearch may not work on non-Anthropic models — use mcp__web__….";
        if !setup.append.contains("mcp__web__web_search") {
            setup.append = if setup.append.is_empty() { line.into() } else { format!("{}\n{line}", setup.append) };
        }
    }

    pub(super) fn remember(&self, provider: Option<Provider>, result: &anyhow::Result<Vec<Hit>>) {
        *self.last.lock().unwrap() = Some(LastSearch {
            provider,
            ok: result.is_ok(),
            at: chrono::Utc::now().to_rfc3339(),
            error: result.as_ref().err().map(|e| clip_chars(&format!("{e:#}"), 300)),
        });
    }
}

fn read_token(path: &Path) -> Option<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let h = v["mcpServers"][SERVER]["headers"]["Authorization"].as_str()?;
    h.strip_prefix("Bearer ").map(str::trim).filter(|t| t.len() >= 32).map(String::from)
}

use crate::util::write_atomic_private as write_private;
