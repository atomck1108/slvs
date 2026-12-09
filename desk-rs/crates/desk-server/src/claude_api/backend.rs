use super::*;

/// Получатель событий одной сессии. Первым приходит `snapshot`. Drop — отписка.
pub type SessionEvents = mpsc::UnboundedReceiver<SessionEvent>;

/// Фильтр по задаче: `Any` — не фильтровать (TS `undefined`), `Is(None)` — сессии без задачи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFilter<'a> {
    Any,
    Is(Option<&'a str>),
}

/// Всё, что панель делает с Claude-сессиями (`claude.ts` + `claude-store.ts`).
#[async_trait]
pub trait ClaudeBackend: Send + Sync {
    /// Запустить сессию (`createSession`). Возвращает её состояние сразу (status `idle`), процесс
    /// claude поднимается в фоне. Шлёт `sessions-changed`.
    async fn create_session(&self, request: CreateSession) -> ClaudeResult<SessionState>;

    /// Состояние открытой сессии.
    fn session(&self, id: &str) -> Option<SessionState>;

    /// PID процесса `claude` открытой сессии (память и CPU его cgroup, `board::limits`).
    fn pid(&self, _id: &str) -> Option<u32> {
        None
    }

    /// Подписаться на события сессии (`/stream`). Первым событием — `snapshot`.
    fn subscribe(&self, id: &str) -> ClaudeResult<SessionEvents>;

    /// Элементы ленты раньше элемента `before` (до `limit`) и сколько ещё осталось раньше них:
    /// снимок `subscribe` присылает только хвост длинной ленты.
    fn items_before(&self, _id: &str, _before: &str, _limit: usize) -> ClaudeResult<ItemsPage> {
        Err(ClaudeError::SessionNotFound)
    }

    /// Последний ответ модели в ленте сессии (текст): по нему решают, ответ ли это на её вопрос.
    fn last_assistant_text(&self, _id: &str) -> Option<String> {
        None
    }

    /// Отправить сообщение (`DeskSession.send`). Ошибка, если сессия закрыта или упала.
    async fn send(&self, id: &str, message: OutgoingMessage) -> ClaudeResult<()>;

    /// Начало очистки контекста: сообщения владельца ждут в очереди сессии (видны в ленте сразу)
    /// до [`ClaudeBackend::end_clear`].
    async fn begin_clear(&self, _id: &str) -> ClaudeResult<()> {
        Ok(())
    }

    /// `/clear` в тот же процесс служебным ходом (без пузыря и итога в ленте). Только между ходами.
    async fn clear_context(&self, id: &str) -> ClaudeResult<()> {
        self.send(id, OutgoingMessage { display_text: "/clear".into(), with_context: false, prompt: "/clear".into(), images: vec![], attachments: vec![] }).await
    }

    /// Конец очистки: передача дел — в начало следующего сообщения, очередь уходит модели.
    async fn end_clear(&self, _id: &str, _handoff: Option<String>) -> ClaudeResult<()> {
        Ok(())
    }

    /// Ответ на карточку разрешения/вопроса/плана (`DeskSession.answer`).
    async fn answer(&self, id: &str, request_id: &str, answer: PermissionAnswer) -> ClaudeResult<()>;

    /// Прервать текущий ход.
    async fn interrupt(&self, id: &str) -> ClaudeResult<()>;

    /// Сменить режим разрешений.
    async fn set_mode(&self, id: &str, mode: PermissionMode) -> ClaudeResult<()>;

    /// Сменить модель открытой сессии (control request `set_model`); `None` — модель по умолчанию
    /// Claude Code.
    async fn set_model(&self, _id: &str, _model: Option<String>) -> ClaudeResult<()> {
        Err(ClaudeError::NotImplemented)
    }

    /// Снять сообщение из очереди (ещё не отправлено модели).
    async fn queue_remove(&self, _id: &str, _item_id: &str) -> ClaudeResult<()> {
        Err(ClaudeError::NotImplemented)
    }

    /// Убрать последнее сообщение владельца и ответ на него из транскрипта разговора `sdk_session_id`
    /// (`expect` — его текст в ленте; другой — ничего не трогать). Возвращает убранный пузырь.
    async fn rewind_last_message(&self, _sdk_session_id: &str, _cwd: &str, _expect: Option<&str>) -> ClaudeResult<ChatItem> {
        Err(ClaudeError::NotImplemented)
    }

    /// Отправить сообщение из очереди сразу, посреди хода (Claude Code вставит его между шагами).
    async fn queue_send_now(&self, _id: &str, _item_id: &str) -> ClaudeResult<()> {
        Err(ClaudeError::NotImplemented)
    }

    /// Зависший ход: прервать, сменить модель и отправить заново неотвеченные сообщения и очередь.
    /// Возвращает, сколько сообщений ушло.
    async fn retry_with_model(&self, _id: &str, _model: Option<String>) -> ClaudeResult<usize> {
        Err(ClaudeError::NotImplemented)
    }

    /// Сообщения владельца в очереди сессии (ждут конца хода), без снятия; `None` — очереди нет.
    fn queued_message(&self, _id: &str) -> Option<OutgoingMessage> {
        None
    }

    /// Перед перезапуском на другой модели: прервать ход и забрать неотвеченные сообщения и очередь
    /// одним сообщением (`failover.rs`). `None` — нечего.
    async fn take_unanswered(&self, _id: &str) -> ClaudeResult<Option<OutgoingMessage>> {
        Ok(None)
    }

    /// Отметить, что сессия — новый разговор вместо слишком большого `prev` (окно чата переходит само).
    fn set_rolled_from(&self, _id: &str, _prev: &str) {}

    /// Заметка в ленте сессии без хода модели (своя доска: трафик агентов у куратора).
    async fn post_notice(&self, _id: &str, _text: &str) -> ClaudeResult<()> {
        Err(ClaudeError::NotImplemented)
    }

    /// Закрыть сессию (нет такой — ничего). Шлёт `sessions-changed`.
    async fn close_session(&self, id: &str);

    /// Закрыть все (выход приложения).
    async fn close_all(&self);

    /// Открытые сессии; `None`/[`TaskFilter::Any`] — без фильтра по полю.
    fn active_sessions(&self, project_id: Option<&str>, task: TaskFilter<'_>) -> Vec<SessionState>;

    /// История прошлой сессии из транскрипта Claude Code (`loadHistory`): инструменты без
    /// результата — `error` «Нет результата (сессия прервана)».
    async fn load_history(&self, sdk_session_id: &str, cwd: &str) -> ClaudeResult<Vec<ChatItem>>;

    /// Сохранённые сессии проекта и задачи, свежие первыми (`storedSessions`).
    fn stored_sessions(&self, project_id: &str, task_key: Option<&str>) -> Vec<StoredSession>;

    /// Запись `sessions.json` по sdkSessionId (`findStoredSession`).
    fn find_stored_session(&self, sdk_session_id: &str) -> Option<StoredSession>;

    /// Сколько сессий у задачи (`storedSessionCount`) — счётчик на карточке задачи.
    fn stored_session_count(&self, project_id: &str, task_key: &str) -> usize;

    /// Все записи `sessions.json`, свежие первыми (менеджер чатов).
    fn all_stored_sessions(&self) -> Vec<StoredSession> {
        Vec::new()
    }

    /// Убрать записи из `sessions.json`; вернуть их как есть (JSON с чужими полями), чтобы «Отменить» вернул.
    fn take_stored_sessions(&self, _ids: &[String]) -> Vec<Value> {
        Vec::new()
    }

    /// Вернуть записи, убранные [`ClaudeBackend::take_stored_sessions`].
    fn restore_stored_sessions(&self, _entries: Vec<Value>) {}

    /// Правила «Разрешать всегда» из чата, которые держит менеджер сессий; `None` — менеджера нет
    /// (тогда читается `permissions.json`).
    fn chat_rules(&self, _project_id: &str) -> Option<desk_claude::rules::ProjectRules> {
        None
    }

    /// Убрать правило из чата у менеджера сессий (и из файла). `false` — менеджера нет.
    fn forget_chat_rule(&self, _project_id: &str, _kind: desk_claude::rules::RuleKind, _value: &str) -> bool {
        false
    }

    /// Чистка правил Bash от не-команд у менеджера сессий (и в файле); `None` — менеджера нет.
    fn clean_chat_rules(&self) -> Option<std::collections::BTreeMap<String, (usize, usize)>> {
        None
    }
}

/// Общий тип ссылки на бэкенд в состоянии сервера.
pub type SharedBackend = Arc<dyn ClaudeBackend>;
