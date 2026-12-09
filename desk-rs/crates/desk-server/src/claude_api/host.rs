use super::*;

// ---------- трейты ----------

/// Сервисы панели, которые нужны сессиям. Реализует сервер, передаёт в конструктор бэкенда.
#[async_trait]
pub trait ClaudeHost: Send + Sync {
    /// Событие в `/api/events` (`sessions-changed`, `tasks-changed` с `source: "claude"`).
    fn emit(&self, event: DeskEvent);
    /// Сбросить кэш git (после хода Claude: мог создать ветки, закоммитить).
    fn invalidate_git(&self);
    /// Push на телефон (`push.ts::notify`, троттлинг по `tag` раз в минуту — внутри).
    /// Для «Claude ждёт»: title `Claude ждёт · <проект>`, tag `perm:<id сессии>`, url —
    /// `#/p/<pid>/t/<encodeURIComponent(key)>` / `#/p/<pid>`.
    async fn notify(&self, message: PushMessage);
    /// Подпись проекта по id («Acme»); неизвестный — сам id.
    fn project_name(&self, project_id: &str) -> String;
    /// Обратно из строки вложения в истории (`[Вложение: имя — /путь]`, `uploads.ts`):
    /// `None`, если путь не внутри `DATA_DIR/uploads`.
    fn attachment_from_path(&self, name: &str, path: &str) -> Option<ChatAttachment>;
    /// Ход сессии закончился: его токены (учёт моделей без цены, например `cursor/*`).
    fn turn_usage(&self, _usage: TurnTokens) {}
    /// У провайдера сессии кончились деньги или квота (BotHub `NOT_ENOUGH_TOKENS`, 402, квота Cursor).
    fn provider_exhausted(&self, _session_id: &str, _project_id: &str, _model: Option<&str>, _info: ProviderExhausted) {}
    /// Claude ждёт разрешения или ответа (реестр «Ждут решения», `approvals.rs`). По умолчанию —
    /// прежний push «Claude ждёт».
    async fn approval_new(&self, request: ApprovalRequest) {
        let title = format!("Claude ждёт · {}", self.project_name(&request.project_id));
        let body = format!("{} — {}", request.session_title, request.what);
        self.notify(PushMessage { title, body, url: request.url, tag: request.tag }).await;
    }
    /// Карточка больше не ждёт: ответили в чате или в уведомлении, CLI отозвал запрос, сессия закрылась.
    fn approval_resolved(&self, _session_id: &str, _request_id: &str, _status: PermissionStatus) {}
    /// Повод сменить модель сессии (`desk_claude::failover`): панель переключает её по цепочке.
    fn failover(&self, _session_id: &str, _trigger: desk_claude::failover::FailoverTrigger) {}
    /// Ход сессии закончился (`is_error` — ошибкой).
    fn turn_ended(&self, _session_id: &str, _is_error: bool) {}
}

/// Запрос разрешения или ответа, который ждёт человека (`ManagerEvent::PermissionWaiting`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApprovalRequest {
    /// id карточки в ленте — им же отвечают (`ClaudeBackend::answer`).
    pub request_id: String,
    pub session_id: String,
    pub project_id: String,
    pub task_key: Option<String>,
    pub session_title: String,
    pub tool_name: String,
    /// «Bash: git push», «Edit: /путь», «вопрос: …», «план на одобрение».
    pub what: String,
    /// Хэш-маршрут фронта к задаче сессии.
    pub url: String,
    /// Прежний тег push «Claude ждёт»: `perm:<id сессии>`.
    pub tag: String,
    /// Модель сессии: от неё подпись «Claude», «OpenAI», «Gemini»… в уведомлениях.
    pub model: Option<String>,
    /// Опасный вызов (`autonomy::Verdict::Danger`): куратору доски — с пометкой «ОПАСНО», allow только с причиной.
    pub dangerous: bool,
    /// Вызов целиком (команда Bash, вход инструмента) — для куратора.
    pub detail: String,
    /// Вход инструмента как есть (`Null` у карточек не из сессии): суть вызова для уведомлений.
    pub input: Value,
    /// Почему спрашивает CLI (`decision_reason`).
    pub reason: Option<String>,
    /// Путь вне папок сессии, из-за которого спрашивают (`blocked_path`).
    pub blocked_path: Option<String>,
    /// Куратор отдал запрос владельцу: почему (`board::permits::escalate`).
    pub escalated: Option<String>,
    /// Можно ответить «Разрешать всегда» (как кнопка в чате сессии).
    pub can_remember: bool,
    /// Что запомнит «Разрешать всегда» панели: части команды Bash или имя инструмента.
    pub remember_label: Vec<String>,
}

/// Токены одного хода сессии (из `usage` Claude Code).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnTokens {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub model: Option<String>,
    /// id элемента `result` в ленте.
    pub result_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// Стоимость хода по оценке Claude Code, $ (у моделей не Claude — не цена провайдера).
    pub cost_usd: f64,
    pub duration_ms: u64,
    pub is_error: bool,
}

/// Страница старых элементов ленты (`GET /api/claude/sessions/:id/items`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemsPage {
    pub items: Vec<ChatItem>,
    /// Сколько элементов ещё раньше этой страницы.
    pub older: usize,
}
