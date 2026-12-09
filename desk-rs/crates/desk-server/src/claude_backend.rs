//! Настоящий [`ClaudeBackend`]: тонкий адаптер над `desk_claude::SessionManager`.
//!
//! Общие типы (`SessionState`, `ClaudeSetup`, статусы, вложения) `claude_api` берёт из
//! `desk_claude` как есть; ленту, события и записи `sessions.json` переводят явные [`From`]
//! без промежуточного `serde_json::Value` (JSON наружу тот же). События менеджера (`sessions-changed`,
//! `tasks-changed`, «Claude ждёт») уходят в [`ClaudeHost`] панели. Подробности —
//! `crates/desk-claude/INTEGRATION.md`.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc};

use crate::claude_api::*;
use crate::types::ChangeSource;


fn failed(e: anyhow::Error) -> ClaudeError {
    let text = format!("{e:#}");
    if text == "Сессия не найдена или уже закрыта" {
        ClaudeError::SessionNotFound
    } else {
        ClaudeError::Failed(text)
    }
}

/// `desk_claude::ClaudeHost` поверх хоста панели: настройка проекта приходит с запросом.
struct HostBridge;

#[async_trait]
impl desk_claude::ClaudeHost for HostBridge {
    fn claude_setup(&self, project_id: &str, _coordinator: bool) -> anyhow::Result<desk_claude::ClaudeSetup> {
        anyhow::bail!("Настройка проекта {project_id} приходит с запросом (CreateSession.setup)")
    }
}

pub struct DeskClaudeBackend {
    manager: Arc<desk_claude::SessionManager>,
}

impl DeskClaudeBackend {
    /// `data_dir` — `DATA_DIR` панели (sessions.json, permissions.json, uploads/). Вызывать внутри tokio.
    pub fn new(data_dir: PathBuf, host: Arc<dyn ClaudeHost>, loop_guard: desk_claude::loop_guard::LoopGuardConfig) -> Arc<Self> {
        Self::with_retries(data_dir, host, loop_guard, desk_claude::failover::DEFAULT_RETRIES, Default::default())
    }

    /// `failover_retries` — `models.fallback.serverErrorRetries` (повторов 5xx/429 до переключения).
    /// `context_limits` — пределы запроса провайдеров и окна моделей (проверка перед `--resume`).
    pub fn with_retries(
        data_dir: PathBuf,
        host: Arc<dyn ClaudeHost>,
        loop_guard: desk_claude::loop_guard::LoopGuardConfig,
        failover_retries: u64,
        context_limits: desk_claude::oversize::ContextLimits,
    ) -> Arc<Self> {
        let config = desk_claude::ManagerConfig { data_dir, loop_guard, failover_retries, context_limits, ..desk_claude::ManagerConfig::from_env() };
        let manager = desk_claude::SessionManager::new(config, Arc::new(HostBridge));
        manager.spawn_idle_reaper();
        manager.spawn_store_flush();
        tokio::spawn(forward_events(manager.events(), host));
        Arc::new(Self { manager })
    }

    pub fn manager(&self) -> &Arc<desk_claude::SessionManager> {
        &self.manager
    }
}

async fn forward_events(mut rx: broadcast::Receiver<desk_claude::ManagerEvent>, host: Arc<dyn ClaudeHost>) {
    use desk_claude::ManagerEvent as E;
    loop {
        let event = match rx.recv().await {
            Ok(e) => e,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        };
        match event {
            E::SessionsChanged => host.emit(DeskEvent::SessionsChanged),
            E::TasksChanged { project } => {
                host.invalidate_git();
                host.emit(DeskEvent::TasksChanged { source: ChangeSource::Claude, project: Some(project) });
            }
            E::TurnUsage(t) => host.turn_usage(TurnTokens {
                session_id: t.session_id,
                sdk_session_id: t.sdk_session_id,
                project_id: t.project_id,
                model: t.model,
                result_id: t.result_id,
                input_tokens: t.usage.input_tokens,
                output_tokens: t.usage.output_tokens,
                cache_read_tokens: t.usage.cache_read_tokens,
                cache_creation_tokens: t.usage.cache_creation_tokens,
                cost_usd: t.cost_usd,
                duration_ms: t.duration_ms,
                is_error: t.is_error,
            }),
            E::PermissionWaiting { session_id, project_id, task_key, session_title, what, url, tag, request_id, tool_name, model, dangerous, detail, input, reason, blocked_path, can_remember, remember_label } => {
                let request = ApprovalRequest {
                    request_id,
                    session_id,
                    project_id,
                    task_key,
                    session_title,
                    tool_name,
                    what,
                    url,
                    tag,
                    model,
                    dangerous,
                    detail,
                    input,
                    reason,
                    blocked_path,
                    escalated: None,
                    can_remember,
                    remember_label,
                };
                host.approval_new(request).await;
            }
            E::PermissionResolved { session_id, request_id, status } => host.approval_resolved(&session_id, &request_id, status),
            E::ProviderExhausted { session_id, project_id, model, info } => host.provider_exhausted(&session_id, &project_id, model.as_deref(), info),
            E::Failover { session_id, trigger, .. } => host.failover(&session_id, trigger),
            E::TurnEnded { session_id, is_error } => host.turn_ended(&session_id, is_error),
        }
    }
}

// ---------- перевод ленты, событий и записей sessions.json ----------
//
// Поле в поле, строки и `Value` переезжают без копий. Отличие одно: у `result` наружу
// `durationMs` дробное и `turns` 32-битное (так было при переводе через `Value`).

impl From<desk_claude::ChatItem> for ChatItem {
    fn from(item: desk_claude::ChatItem) -> Self {
        use desk_claude::ChatItem as C;
        match item {
            C::User { id, ts, text, with_context, attachments, queued } => Self::User { id, ts, text, with_context, attachments, queued },
            C::Assistant { id, ts, text, streaming, parent_id } => Self::Assistant { id, ts, text, streaming, parent_id },
            C::Thinking { id, ts, text } => Self::Thinking { id, ts, text },
            C::Tool { id, ts, name, input, status, result, parent_id, end_ts, subagent } => {
                Self::Tool { id, ts, name, input, status, result, parent_id, end_ts, subagent }
            }
            C::Permission {
                id,
                ts,
                tool_name,
                tool_use_id,
                input,
                title,
                description,
                reason,
                can_remember,
                remember_label,
                default_to_no,
                questions,
                status,
                subagent,
            } => Self::Permission {
                id,
                ts,
                tool_name,
                tool_use_id,
                input,
                title,
                description,
                reason,
                can_remember,
                remember_label,
                default_to_no,
                questions,
                status,
                subagent,
            },
            C::Result { id, ts, cost_usd, duration_ms, turns, is_error, text, recover } => Self::Result {
                id,
                ts,
                cost_usd,
                duration_ms: duration_ms as f64,
                turns: u32::try_from(turns).unwrap_or(u32::MAX),
                is_error,
                text,
                recover,
            },
            C::Notice { id, ts, level, text } => Self::Notice { id, ts, level, text },
        }
    }
}

impl From<ChatItem> for desk_claude::ChatItem {
    fn from(item: ChatItem) -> Self {
        use ChatItem as C;
        match item {
            C::User { id, ts, text, with_context, attachments, queued } => Self::User { id, ts, text, with_context, attachments, queued },
            C::Assistant { id, ts, text, streaming, parent_id } => Self::Assistant { id, ts, text, streaming, parent_id },
            C::Thinking { id, ts, text } => Self::Thinking { id, ts, text },
            C::Tool { id, ts, name, input, status, result, parent_id, end_ts, subagent } => {
                Self::Tool { id, ts, name, input, status, result, parent_id, end_ts, subagent }
            }
            C::Permission {
                id,
                ts,
                tool_name,
                tool_use_id,
                input,
                title,
                description,
                reason,
                can_remember,
                remember_label,
                default_to_no,
                questions,
                status,
                subagent,
            } => Self::Permission {
                id,
                ts,
                tool_name,
                tool_use_id,
                input,
                title,
                description,
                reason,
                can_remember,
                remember_label,
                default_to_no,
                questions,
                status,
                subagent,
            },
            // Как `lenient_u64` у `desk_claude`: целое из любого числа, отрицательное и NaN — ноль.
            C::Result { id, ts, cost_usd, duration_ms, turns, is_error, text, recover } => Self::Result {
                id,
                ts,
                cost_usd,
                duration_ms: if duration_ms.is_finite() && duration_ms > 0.0 { duration_ms.round() as u64 } else { 0 },
                turns: turns.into(),
                is_error,
                text,
                recover,
            },
            C::Notice { id, ts, level, text } => Self::Notice { id, ts, level, text },
        }
    }
}

impl From<desk_claude::SessionEvent> for SessionEvent {
    fn from(ev: desk_claude::SessionEvent) -> Self {
        use desk_claude::SessionEvent as E;
        match ev {
            E::Snapshot { state, items, older } => Self::Snapshot { state, items: items.into_iter().map(Into::into).collect(), older },
            E::State { state } => Self::State { state },
            E::Item { item } => Self::Item { item: item.into() },
            E::Delta { id, text } => Self::Delta { id, text },
            E::Removed { id } => Self::Removed { id },
            E::Activity { at, what } => Self::Activity { at, what },
        }
    }
}

/// Неизвестные поля записи (`extra`) панели не нужны — их хранит и пишет обратно `desk_claude`.
impl From<desk_claude::StoredSession> for StoredSession {
    fn from(s: desk_claude::StoredSession) -> Self {
        Self {
            sdk_session_id: s.sdk_session_id,
            project_id: s.project_id,
            task_key: s.task_key,
            cwd: s.cwd,
            coordinator: s.coordinator,
            title: s.title,
            created_at: s.created_at,
            last_active_at: s.last_active_at,
        }
    }
}

impl From<PermissionAnswer> for desk_claude::PermissionAnswer {
    fn from(a: PermissionAnswer) -> Self {
        match a {
            PermissionAnswer::Allow { remember, answers, mode } => Self::Allow {
                remember,
                answers: answers.map(|a| a.into_iter().map(|(q, v)| (q, serde_json::Value::String(v))).collect()),
                mode,
            },
            PermissionAnswer::Deny { message } => Self::Deny { message },
        }
    }
}

fn task_filter(task: TaskFilter<'_>) -> Option<Option<&str>> {
    match task {
        TaskFilter::Any => None,
        TaskFilter::Is(t) => Some(t),
    }
}

#[async_trait]
impl ClaudeBackend for DeskClaudeBackend {
    async fn create_session(&self, r: CreateSession) -> ClaudeResult<SessionState> {
        let req = desk_claude::CreateSession {
            project_id: r.project_id,
            task_key: r.task_key,
            coordinator: Some(r.coordinator),
            title: r.title,
            resume: r.resume,
            permission_mode: r.permission_mode,
            model: r.model,
            history: Some(r.history.into_iter().map(Into::into).collect()),
            setup: Some(r.setup),
            launch: desk_claude::Launch {
                executable: r.launch.executable.map(PathBuf::from),
                env: Some(desk_claude::EnvSource::Proxy { base_url: r.launch.base_url, auth_token: r.launch.auth_token }),
                default_model: r.launch.default_model,
            },
            handoff: None,
        };
        self.manager.create(req).await.map_err(failed)
    }

    fn session(&self, id: &str) -> Option<SessionState> {
        self.manager.get(id).map(|s| s.state())
    }

    fn pid(&self, id: &str) -> Option<u32> {
        self.manager.get(id).and_then(|s| s.pid())
    }

    fn subscribe(&self, id: &str) -> ClaudeResult<SessionEvents> {
        let mut inner = self.manager.subscribe_channel(id).map_err(|_| ClaudeError::SessionNotFound)?;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut first = true;
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    ev = inner.recv() => match ev {
                        Some(ev) => {
                            if tx.send(ev.into()).is_err() { break }
                            // Снимок — копия всей ленты: освобождённое после него отдаём системе.
                            if std::mem::take(&mut first) {
                                desk_claude::mem::trim_heap();
                            }
                        }
                        None => break,
                    },
                }
            }
        });
        Ok(rx)
    }

    fn items_before(&self, id: &str, before: &str, limit: usize) -> ClaudeResult<ItemsPage> {
        let (items, older) = self.manager.items_before(id, before, limit).map_err(|_| ClaudeError::SessionNotFound)?;
        Ok(ItemsPage { items: items.into_iter().map(Into::into).collect(), older })
    }

    fn last_assistant_text(&self, id: &str) -> Option<String> {
        self.manager.last_assistant_text(id)
    }

    async fn send(&self, id: &str, m: OutgoingMessage) -> ClaudeResult<()> {
        let input = desk_claude::UserInput {
            display_text: m.display_text,
            with_context: m.with_context,
            prompt: m.prompt,
            images: m.images.into_iter().map(|i| desk_claude::InlineImage { mime: i.mime, data: i.data }).collect(),
            attachments: m.attachments,
        };
        self.manager.send_input(id, input).map_err(failed)
    }

    async fn begin_clear(&self, id: &str) -> ClaudeResult<()> {
        self.manager.begin_clear(id).map_err(failed)
    }

    async fn clear_context(&self, id: &str) -> ClaudeResult<()> {
        self.manager.clear_context(id).map_err(failed)
    }

    async fn end_clear(&self, id: &str, handoff: Option<String>) -> ClaudeResult<()> {
        self.manager.end_clear(id, handoff).map_err(failed)
    }

    async fn answer(&self, id: &str, request_id: &str, answer: PermissionAnswer) -> ClaudeResult<()> {
        self.manager.answer_permission(id, request_id, answer.into()).map_err(failed)
    }

    async fn interrupt(&self, id: &str) -> ClaudeResult<()> {
        // Прерывание из панели (владелец, остановка на 95 %, заморозка) — оборванный ход сам не продолжается.
        self.manager.interrupt_by_owner(id).await.map_err(failed)
    }

    fn queued_message(&self, id: &str) -> Option<OutgoingMessage> {
        self.manager.queued(id).map(|i| OutgoingMessage {
            display_text: i.display_text,
            with_context: i.with_context,
            prompt: i.prompt,
            images: i.images.into_iter().map(|x| InlineImage { mime: x.mime, data: x.data }).collect(),
            attachments: i.attachments,
        })
    }

    async fn set_mode(&self, id: &str, mode: PermissionMode) -> ClaudeResult<()> {
        self.manager.set_mode(id, mode).await.map_err(failed)
    }

    async fn set_model(&self, id: &str, model: Option<String>) -> ClaudeResult<()> {
        self.manager.set_model(id, model).await.map_err(failed)
    }

    async fn queue_remove(&self, id: &str, item_id: &str) -> ClaudeResult<()> {
        self.manager.queue_remove(id, item_id).map_err(failed)
    }

    async fn rewind_last_message(&self, sdk_session_id: &str, cwd: &str, expect: Option<&str>) -> ClaudeResult<ChatItem> {
        self.manager.rewind_last_message(sdk_session_id, Some(cwd), expect).await.map(Into::into).map_err(failed)
    }

    async fn queue_send_now(&self, id: &str, item_id: &str) -> ClaudeResult<()> {
        self.manager.queue_send_now(id, item_id).map_err(failed)
    }

    async fn retry_with_model(&self, id: &str, model: Option<String>) -> ClaudeResult<usize> {
        self.manager.retry_with_model(id, model).await.map_err(failed)
    }

    async fn take_unanswered(&self, id: &str) -> ClaudeResult<Option<OutgoingMessage>> {
        let input = self.manager.take_unanswered(id).await.map_err(failed)?;
        Ok(input.map(|i| OutgoingMessage {
            display_text: i.display_text,
            with_context: i.with_context,
            prompt: i.prompt,
            images: i.images.into_iter().map(|x| InlineImage { mime: x.mime, data: x.data }).collect(),
            attachments: i.attachments,
        }))
    }

    fn set_rolled_from(&self, id: &str, prev: &str) {
        if let Some(s) = self.manager.get(id) {
            s.set_rolled_from(prev);
        }
    }

    async fn post_notice(&self, id: &str, text: &str) -> ClaudeResult<()> {
        let s = self.manager.get(id).ok_or(ClaudeError::SessionNotFound)?;
        s.post_notice(text);
        Ok(())
    }

    async fn close_session(&self, id: &str) {
        self.manager.close(id);
    }

    async fn close_all(&self) {
        self.manager.close_all();
    }

    fn active_sessions(&self, project_id: Option<&str>, task: TaskFilter<'_>) -> Vec<SessionState> {
        self.manager.active(project_id, task_filter(task))
    }

    async fn load_history(&self, sdk_session_id: &str, cwd: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(self.manager.history(sdk_session_id, Some(cwd)).await.into_iter().map(Into::into).collect())
    }

    fn stored_sessions(&self, project_id: &str, task_key: Option<&str>) -> Vec<StoredSession> {
        self.manager.stored(project_id, task_key).into_iter().map(Into::into).collect()
    }

    fn find_stored_session(&self, sdk_session_id: &str) -> Option<StoredSession> {
        self.manager.find_stored(sdk_session_id).map(Into::into)
    }

    fn stored_session_count(&self, project_id: &str, task_key: &str) -> usize {
        self.manager.stored_count(project_id, task_key)
    }

    fn all_stored_sessions(&self) -> Vec<StoredSession> {
        self.manager.all_stored().into_iter().map(Into::into).collect()
    }

    fn take_stored_sessions(&self, ids: &[String]) -> Vec<serde_json::Value> {
        self.manager.take_stored(ids).iter().filter_map(|s| serde_json::to_value(s).ok()).collect()
    }

    fn chat_rules(&self, project_id: &str) -> Option<desk_claude::rules::ProjectRules> {
        Some(self.manager.rules().list(project_id))
    }

    fn forget_chat_rule(&self, project_id: &str, kind: desk_claude::rules::RuleKind, value: &str) -> bool {
        self.manager.rules().forget(project_id, kind, value);
        true
    }

    fn clean_chat_rules(&self) -> Option<std::collections::BTreeMap<String, (usize, usize)>> {
        Some(self.manager.rules().clean_junk())
    }

    fn restore_stored_sessions(&self, entries: Vec<serde_json::Value>) {
        let entries = entries.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
        self.manager.restore_stored(entries);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use serde_json::json;

    /// Прежний перевод через `Value` — эталон для [`From`].
    fn via_value<A: Serialize, B: DeserializeOwned>(a: &A) -> B {
        serde_json::from_value(serde_json::to_value(a).unwrap()).unwrap()
    }

    fn json<T: Serialize>(t: &T) -> String {
        serde_json::to_string(t).unwrap()
    }

    /// [`From`] дают байт в байт тот же JSON, что прежний перевод через `Value`.
    #[test]
    fn from_matches_value_round_trip() {
        let items = json!([
            { "kind": "user", "id": "u", "ts": "t", "text": "x", "withContext": false, "attachments": [{ "name": "a", "image": true, "url": "/u" }], "queued": true },
            { "kind": "assistant", "id": "a", "ts": "t", "text": "x", "streaming": true, "parentId": null },
            { "kind": "thinking", "id": "th", "ts": "t", "text": "x" },
            { "kind": "tool", "id": "t1", "ts": "t", "name": "Bash", "input": { "command": "ls", "n": 1.5 }, "status": "ok", "result": "r", "parentId": null, "endTs": "e" },
            { "kind": "tool", "id": "t2", "ts": "t", "name": "Agent", "input": { "description": "d" }, "status": "running", "result": null, "parentId": "t0",
              "subagent": { "model": "claude-sonnet-5-5", "agentId": "a1", "background": true } },
            { "kind": "permission", "id": "p", "ts": "t", "toolName": "AskUserQuestion", "toolUseId": "t1", "input": {}, "title": null,
              "description": null, "reason": null, "canRemember": false, "rememberLabel": ["git"], "defaultToNo": false,
              "questions": [{ "question": "q", "header": "h", "multiSelect": true, "options": [{ "label": "l", "description": "d" }] }],
              "status": "pending", "subagent": "Проверить тесты" },
            { "kind": "result", "id": "r", "ts": "t", "costUsd": 0.5, "durationMs": 7002.4, "turns": 2, "isError": true, "text": null, "recover": "continue" },
            { "kind": "notice", "id": "n", "ts": "t", "level": "info", "text": "x" }
        ]);
        let state = json!({ "id": "s", "sdkSessionId": null, "projectId": "p", "taskKey": null, "coordinator": false, "title": "t",
            "status": "idle", "permissionMode": "dontAsk", "model": null, "cwd": "/w", "costUsd": 0.0, "createdAt": "t",
            "mcp": [{ "name": "agtx", "status": "connected" }], "error": null,
            "loopAlert": { "kind": "tool", "count": 3, "what": "Bash: git status", "autoInterruptAt": 5, "interrupted": false, "at": "t" } });

        let theirs: Vec<desk_claude::ChatItem> = serde_json::from_value(items.clone()).unwrap();
        let ours: Vec<ChatItem> = theirs.clone().into_iter().map(Into::into).collect();
        assert_eq!(json(&ours), json(&via_value::<_, Vec<ChatItem>>(&theirs)));
        assert!(json(&ours).contains(r#""durationMs":7002.0"#));
        let back: Vec<desk_claude::ChatItem> = ours.clone().into_iter().map(Into::into).collect();
        assert_eq!(back, via_value::<_, Vec<desk_claude::ChatItem>>(&ours));

        for ev in [
            json!({ "type": "snapshot", "state": state, "items": items, "older": 3 }),
            json!({ "type": "state", "state": state }),
            json!({ "type": "item", "item": items[6] }),
            json!({ "type": "delta", "id": "a", "text": "x" }),
            json!({ "type": "removed", "id": "u" }),
            json!({ "type": "activity", "at": "t", "what": "thinking" }),
        ] {
            let theirs: desk_claude::SessionEvent = serde_json::from_value(ev).unwrap();
            assert_eq!(json(&SessionEvent::from(theirs.clone())), json(&via_value::<_, SessionEvent>(&theirs)));
        }

        let mut extra = serde_json::Map::new();
        extra.insert("future".into(), json!(1));
        let stored = desk_claude::StoredSession {
            sdk_session_id: "x".into(),
            project_id: "p".into(),
            task_key: Some("agtx:1".into()),
            cwd: None,
            coordinator: Some(true),
            title: "t".into(),
            created_at: "c".into(),
            last_active_at: "l".into(),
            extra,
        };
        assert_eq!(json(&StoredSession::from(stored.clone())), json(&via_value::<_, StoredSession>(&stored)));

        for answer in [
            json!({ "behavior": "allow", "remember": true, "answers": { "q": "a", "b": "c" }, "mode": "plan" }),
            json!({ "behavior": "deny", "message": "нет" }),
        ] {
            let ours: PermissionAnswer = serde_json::from_value(answer).unwrap();
            assert_eq!(desk_claude::PermissionAnswer::from(ours.clone()), via_value::<_, desk_claude::PermissionAnswer>(&ours));
        }
    }
}
