use super::*;

// ---------- конфиг ----------

/// Роль сессии: своя цепочка у каждой.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Чаты.
    Default,
    /// Куратор доски.
    Curator,
    /// Агенты задач доски.
    Task,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Default, Role::Curator, Role::Task];
    pub fn key(self) -> &'static str {
        match self {
            Role::Default => "default",
            Role::Curator => "curator",
            Role::Task => "task",
        }
    }
    pub(super) fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == s)
    }
    /// Агентская роль: модель без инструментов не годится.
    pub fn agentic(self) -> bool {
        matches!(self, Role::Curator | Role::Task)
    }
}

/// Роль по сессии: координатор — куратор, `board:<id>` — агент задачи, остальное — чат.
pub fn role_of(s: &SessionState) -> Role {
    if s.coordinator {
        Role::Curator
    } else if crate::board::session::task_of_key(s.task_key.as_deref()).is_some() {
        Role::Task
    } else {
        Role::Default
    }
}

/// Цепочки по ролям; `None` — не задана (берётся общая, иначе [`DEFAULT_CHAIN`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chains {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curator: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Vec<String>>,
}

impl Chains {
    fn from_value(v: &Value) -> Chains {
        let list = |k: &str| -> Option<Vec<String>> {
            match v.get(k)? {
                Value::Array(a) => Some(a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()),
                Value::String(s) if !s.trim().is_empty() => Some(vec![s.trim().to_string()]),
                _ => None,
            }
        };
        Chains { default: list("default"), curator: list("curator"), task: list("task") }
    }
    pub fn get(&self, role: Role) -> Option<&Vec<String>> {
        match role {
            Role::Default => self.default.as_ref(),
            Role::Curator => self.curator.as_ref(),
            Role::Task => self.task.as_ref(),
        }
    }
    pub(super) fn set(&mut self, role: Role, chain: Option<Vec<String>>) {
        match role {
            Role::Default => self.default = chain,
            Role::Curator => self.curator = chain,
            Role::Task => self.task = chain,
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        self.default.is_none() && self.curator.is_none() && self.task.is_none()
    }
}

/// `models.fallback` конфига (и `projects[].models.fallback` — цепочки проекта).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverConfig {
    pub enabled: bool,
    pub chains: Chains,
    pub projects: BTreeMap<String, Chains>,
    /// Вернуться на свою модель, когда её провайдер снова доступен (`returnToPreferred`, по умолчанию да).
    pub return_to_preferred: bool,
    /// Не больше стольких переключений одной сессии за час (`maxSwitchesPerHour`, 2): без петель.
    /// Возвраты ограничены отдельно: `returnHoldMinutes`, проверочный запрос и «скакала — остаётся».
    pub max_per_hour: usize,
    /// Не возвращаться на свою модель раньше стольких минут после переключения (`returnHoldMinutes`, 30).
    pub return_hold_mins: i64,
    /// Повторов CLI с 5xx/429 до переключения (`serverErrorRetries`, 3).
    pub server_error_retries: u64,
    /// Сообщение после переключения, если повторять нечего (`continueText`).
    pub continue_text: String,
    /// Модели без инструментов сверх встроенного списка (`noTools`).
    pub no_tools: Vec<String>,
    /// Уведомление — одно на пачку переключений за столько секунд (`notifyBatchSeconds`, 20).
    pub batch_secs: u64,
    /// Остыть провайдеру после 5xx (`serverErrorCooldownMinutes`, 10) и модели после «не поддерживается»
    /// (`modelCooldownHours`, 6); лимит без времени сброса — `rateLimitCooldownMinutes` (30).
    pub server_cooldown_mins: i64,
    pub model_cooldown_hours: i64,
    pub rate_cooldown_mins: i64,
    /// Отметка «исчерпан» по ошибке старше стольких минут снимается перед проверкой возврата
    /// (`probeMinutes`, 30; 0 — не снимать): квота могла обновиться, а ходов на провайдере нет.
    pub probe_mins: i64,
    /// Куратор и агент доски на модель с меньшим окном, чем нынешний разговор: новый разговор с
    /// передачей дел вместо `--resume` огромного транскрипта (`freshOnSmallContext`, по умолчанию да).
    pub fresh_on_small_context: bool,
    /// Окна моделей сверх встроенной таблицы: (часть id, токены) — `contextWindows: {"gpt-4o": 128000}`.
    pub context_windows: Vec<(String, u64)>,
}

impl Default for FailoverConfig {
    fn default() -> Self {
        FailoverConfig {
            enabled: true,
            chains: Chains::default(),
            projects: BTreeMap::new(),
            return_to_preferred: true,
            max_per_hour: 2,
            return_hold_mins: 30,
            server_error_retries: desk_claude::failover::DEFAULT_RETRIES,
            continue_text: "Модель сменилась — продолжай с того места, где остановился.".into(),
            no_tools: vec![],
            batch_secs: 20,
            server_cooldown_mins: 10,
            model_cooldown_hours: 6,
            rate_cooldown_mins: 30,
            probe_mins: 30,
            fresh_on_small_context: true,
            context_windows: vec![],
        }
    }
}

impl FailoverConfig {
    pub fn from_config(v: &Value, projects: &Value) -> FailoverConfig {
        let d = FailoverConfig::default();
        let num = |k: &str, def: i64| v.get(k).and_then(Value::as_i64).filter(|n| *n >= 0).unwrap_or(def);
        let mut per_project = BTreeMap::new();
        for p in projects.as_array().into_iter().flatten() {
            let (Some(id), Some(f)) = (p.get("id").and_then(Value::as_str), p.get("models").and_then(|m| m.get("fallback"))) else { continue };
            let c = Chains::from_value(f);
            if !c.is_empty() {
                per_project.insert(id.to_string(), c);
            }
        }
        FailoverConfig {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            chains: Chains::from_value(v),
            projects: per_project,
            return_to_preferred: v.get("returnToPreferred").and_then(Value::as_bool).unwrap_or(true),
            max_per_hour: num("maxSwitchesPerHour", d.max_per_hour as i64) as usize,
            return_hold_mins: num("returnHoldMinutes", d.return_hold_mins),
            server_error_retries: num("serverErrorRetries", d.server_error_retries as i64) as u64,
            continue_text: v.get("continueText").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(String::from).unwrap_or(d.continue_text),
            no_tools: v.get("noTools").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_ascii_lowercase).collect()).unwrap_or_default(),
            batch_secs: num("notifyBatchSeconds", d.batch_secs as i64) as u64,
            server_cooldown_mins: num("serverErrorCooldownMinutes", d.server_cooldown_mins),
            model_cooldown_hours: num("modelCooldownHours", d.model_cooldown_hours),
            rate_cooldown_mins: num("rateLimitCooldownMinutes", d.rate_cooldown_mins),
            probe_mins: num("probeMinutes", d.probe_mins),
            fresh_on_small_context: v.get("freshOnSmallContext").and_then(Value::as_bool).unwrap_or(true),
            context_windows: v
                .get("contextWindows")
                .and_then(Value::as_object)
                .map(|m| m.iter().filter_map(|(k, v)| v.as_u64().filter(|n| *n > 0).map(|n| (k.to_ascii_lowercase(), n))).collect())
                .unwrap_or_default(),
        }
    }

    /// Окно контекста модели (токены): из `contextWindows`, иначе из встроенной таблицы; `None` — неизвестно.
    pub fn context_window(&self, model: &str) -> Option<u64> {
        let m = model.to_ascii_lowercase();
        if let Some((_, n)) = self.context_windows.iter().filter(|(k, _)| m.contains(k.as_str())).max_by_key(|(k, _)| k.len()) {
            return Some(*n);
        }
        default_context_window(&m)
    }
}

/// Встроенная таблица окон — общая с проверкой перед `--resume` (`desk_claude::oversize`).
pub use desk_claude::oversize::default_context_window;
