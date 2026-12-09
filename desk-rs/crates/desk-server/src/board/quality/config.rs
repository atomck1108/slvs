//! Настройки ворот проекта (`quality` в `projects.json`) и шаблоны путей для `onlyIf`/`sensitive`.

use super::*;

// ---------- настройки ----------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Check {
    pub name: String,
    pub command: String,
    pub timeout: Duration,
    /// Только если в ветке задачи поменялись файлы под этими шаблонами (`*`, `**`, `?`); пусто — всегда.
    pub only_if: Vec<String>,
    /// Только для задач этого репозитория (имя из `repos` проекта); пусто — для всех.
    pub repo: Option<String>,
    /// Известные красные тесты репозитория задачи (`knownRed`, заполняют ворота): падение только на них — не провал.
    pub known_red: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewMode {
    #[default]
    Off,
    /// Когда дифф больше `bigLines` строк или трогает `sensitive`.
    Big,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewConfig {
    pub mode: ReviewMode,
    pub big_lines: usize,
    pub sensitive: Vec<String>,
    /// Модель ревьюера; пусто — другая, чем у агента (из `retryModels` или цепочки `task`).
    pub model: Option<String>,
    /// Потолок контекста сессии ревьюера (токенов): дальше ревью прерывается.
    pub max_tokens: u64,
    pub timeout: Duration,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        ReviewConfig { mode: ReviewMode::Off, big_lines: 400, sensitive: vec![], model: None, max_tokens: 60_000, timeout: Duration::from_secs(600) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityConfig {
    pub checks: Vec<Check>,
    /// Влить базу в ветку задачи перед проверками (по умолчанию да).
    pub presync: bool,
    pub review: ReviewConfig,
    /// После стольких возвратов подряд — перезапуск на другой модели (0 — никогда).
    pub retry_other_model_after: u32,
    /// Сколько раз задачу можно вернуть в работу; следующий провал — стоп и сводка куратору.
    pub max_returns: u32,
    /// Модели для перезапуска по порядку; пусто — доступные из цепочки роли `task` (`failover.rs`).
    pub retry_models: Vec<String>,
    /// Сколько раз перезапустить упавшую проверку на том же коммите (0 — не перезапускать; таймаут — не больше раза).
    pub flaky_retries: u32,
    /// `knownRed` как есть: список на репозиторий (`known_red.rs`).
    pub known_red: Value,
}

impl Default for QualityConfig {
    fn default() -> Self {
        QualityConfig { checks: vec![], presync: true, review: ReviewConfig::default(), retry_other_model_after: 2, max_returns: 2, retry_models: vec![], flaky_retries: 1, known_red: Value::Null }
    }
}

/// Список шаблонов: массив строк или строка через запятую/пробел.
fn globs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        Value::String(s) => s.split([',', ' ', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        _ => vec![],
    }
}

fn secs(v: &Value, def: u64, max: u64) -> Duration {
    Duration::from_secs(v.as_u64().map(|n| n.clamp(1, max)).unwrap_or(def))
}

impl QualityConfig {
    pub fn from_value(v: &Value) -> QualityConfig {
        let d = QualityConfig::default();
        let checks = v["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let command = c["command"].as_str().map(str::trim).filter(|s| !s.is_empty())?.to_string();
                let name = c["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| store::clip(&command, 40));
                let repo = c["repo"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
                Some(Check { name, command, timeout: secs(&c["timeout"], 900, 4 * 3600), only_if: globs(&c["onlyIf"]), repo, known_red: vec![] })
            })
            .collect();
        let r = &v["independentReview"];
        let rd = ReviewConfig::default();
        let mode = match r.as_str().or(r["mode"].as_str()) {
            Some("big") => ReviewMode::Big,
            Some("always") => ReviewMode::Always,
            _ => ReviewMode::Off,
        };
        QualityConfig {
            checks,
            presync: v["presync"].as_bool().unwrap_or(d.presync),
            review: ReviewConfig {
                mode,
                big_lines: r["bigLines"].as_u64().map(|n| n as usize).unwrap_or(rd.big_lines),
                sensitive: globs(&r["sensitive"]),
                model: r["model"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from),
                max_tokens: r["maxTokens"].as_u64().map(|n| n.clamp(5_000, 1_000_000)).unwrap_or(rd.max_tokens),
                timeout: secs(&r["timeout"], rd.timeout.as_secs(), 3600),
            },
            retry_other_model_after: v["retryOtherModelAfter"].as_u64().map(|n| n.min(100) as u32).unwrap_or(d.retry_other_model_after),
            max_returns: v["maxReturns"].as_u64().map(|n| n.min(100) as u32).unwrap_or(d.max_returns),
            retry_models: globs(&v["retryModels"]),
            flaky_retries: v["flakyRetries"].as_u64().map(|n| n.min(3) as u32).unwrap_or(d.flaky_retries),
            known_red: v["knownRed"].clone(),
        }
    }

    /// Проверки для задачи репозитория `repo` (имя): чужие (`repo`) отброшены, `known_red` заполнен.
    pub fn checks_for(&self, repo: &str) -> Vec<Check> {
        let known = super::known_red::list_for(&self.known_red, repo);
        self.checks.iter().filter(|c| c.repo.as_deref().is_none_or(|r| r == repo)).map(|c| Check { known_red: known.clone(), ..c.clone() }).collect()
    }

    /// Настройки проекта из хранилища (`projects.json`); нет записи — по умолчанию.
    pub fn for_project(desk: &Desk, pid: &str) -> QualityConfig {
        let entry = crate::project_store::stored_project(&desk.paths.data_dir, pid);
        QualityConfig::from_value(entry.as_ref().map(|e| &e["quality"]).unwrap_or(&Value::Null))
    }
}

// ---------- шаблоны путей ----------

/// Шаблон пути в регулярное выражение: `**` — любые папки, `*` и `?` — внутри имени. Шаблон без `/`
/// — по имени файла в любой папке.
pub(crate) fn glob_regex(pattern: &str) -> Option<regex::Regex> {
    let p = pattern.trim().trim_start_matches("./");
    let mut re = String::from("^");
    if !p.contains('/') {
        re.push_str("(?:.*/)?");
    }
    let chars: Vec<char> = p.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                if chars.get(i + 2) == Some(&'/') {
                    re.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    re.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    // Папка без шаблона (`src/`) — всё внутри.
    if p.ends_with('/') {
        re.push_str(".*");
    }
    re.push('$');
    regex::Regex::new(&re).ok()
}

pub fn any_match(patterns: &[String], files: &[String]) -> bool {
    patterns.iter().filter_map(|p| glob_regex(p)).any(|re| files.iter().any(|f| re.is_match(f)))
}
