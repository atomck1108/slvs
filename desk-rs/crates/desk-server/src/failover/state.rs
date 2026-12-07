use super::*;

// ---------- состояние ----------

/// Сессия, которая сейчас не на своей модели.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Switched {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub task_key: Option<String>,
    pub role: Role,
    pub title: String,
    /// Своя модель (на неё сессия вернётся); `None` — по умолчанию Claude Code.
    pub preferred: Option<String>,
    pub current: Option<String>,
    pub reason: String,
    pub kind: String,
    pub at: String,
    /// Модель скакала (переключение → возврат → переключение за час): сама больше не возвращается.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sticky: bool,
}

impl Switched {
    /// Та же сессия или разговор; у агента задачи — и та же задача: панель перезапускает его сама
    /// (`retry_model`, фаза, MCP), и новая сессия по-прежнему не на своей модели.
    pub(super) fn matches(&self, s: &SessionState) -> bool {
        self.session_id == s.id
            || (self.sdk_session_id.is_some() && self.sdk_session_id == s.sdk_session_id)
            || (self.role == Role::Task && self.task_key.is_some() && self.task_key == s.task_key && self.project_id == s.project_id && role_of(s) == Role::Task)
    }
}

/// Строка списка «Переключения» на странице «Лимиты».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchEvent {
    pub at: String,
    pub session_id: String,
    /// Разговор CLI: по нему считаются переключения сессии и после перезапуска.
    #[serde(default)]
    pub sdk_session_id: Option<String>,
    pub title: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub role: Role,
    pub from: Option<String>,
    pub to: Option<String>,
    pub reason: String,
    /// `switch` — переключено, `return` — вернулась на свою, `none` — переключиться не на что,
    /// `capped` — слишком много переключений за час.
    pub kind: String,
    /// Перезапуск CLI через границу подписки (`--resume`).
    #[serde(default)]
    pub restarted: bool,
    /// Кто сменил: `failover`, `return`, `owner`, `router`, `restart`.
    #[serde(default)]
    pub by: String,
}

/// Провайдер или модель временно не берётся (лимит до сброса, 5xx, модель не поддерживается).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cooldown {
    pub until: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    pub switched: Vec<Switched>,
    pub events: Vec<SwitchEvent>,
    /// Ключ — маршрут (`claude`, `cursor`, `bothub`, `other`) или `model:<id>`.
    pub cooldowns: BTreeMap<String, Cooldown>,
    /// «Модель закреплена» (id CLI разговора или сессии): автоматических возвратов нет.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub pinned: BTreeSet<String>,
    /// Сессии, чей ход сорвался, а переключиться было не на что (или лимит переключений): ждут,
    /// пока модель освободится, и продолжаются сами — одно «продолжай» на один срыв.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parked: Vec<Parked>,
}

/// Сессия ждёт продолжения: ход сорвался из-за недоступной модели, переключиться было не на что.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Parked {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub role: Role,
    pub title: String,
    /// Модель, на которой сорвалось.
    pub model: Option<String>,
    pub reason: String,
    /// Повод срыва: по нему — переключение, когда в цепочке появится доступная модель.
    pub trigger: FailoverTrigger,
    pub at: String,
}

impl Parked {
    pub(super) fn matches(&self, s: &SessionState) -> bool {
        self.session_id == s.id || (self.sdk_session_id.is_some() && self.sdk_session_id == s.sdk_session_id)
    }
}

/// Цепочки, заданные в панели (поверх конфига).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    #[serde(flatten)]
    pub global: Chains,
    pub projects: BTreeMap<String, Chains>,
}

pub(super) fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub(super) fn parse(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

pub(super) fn hhmm(s: &str) -> String {
    parse(s).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

pub(super) fn name(m: Option<&str>) -> String {
    m.filter(|m| !m.is_empty()).unwrap_or("по умолчанию").to_string()
}

pub(super) fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub(super) fn save_json<T: Serialize>(path: &Path, v: &T) {
    if let Err(e) = crate::util::write_json_pretty(path, v) {
        tracing::warn!("не записать {}: {e:#}", path.display());
    }
}

impl Switched {
    /// «Claude», «BotHub», «Cursor» — провайдер своей модели.
    pub(super) fn provider_label(&self) -> &'static str {
        match route(self.preferred.as_deref()) {
            "other" => "",
            r => desk_claude::exhaustion::route_label(r),
        }
    }
}
