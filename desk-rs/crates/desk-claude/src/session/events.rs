//! Применение сообщений stream-json CLI к состоянию сессии и ленте.

use super::*;

impl DeskSession {

    pub(super) fn handle(&self, m: CliMessage) {
        let mut inner = self.inner.lock().unwrap();
        inner.last_activity = Instant::now();
        let what = parse::event_label(&m);
        // Только сама модель, не фоновый субагент: его события идут и после итога хода.
        let top = match &m {
            CliMessage::StreamEvent(e) => e.parent_tool_use_id.is_none(),
            CliMessage::Assistant(a) => a.parent_tool_use_id.is_none(),
            _ => false,
        };
        if top {
            self.reopen_late_turn(&mut inner);
        }
        if let Some(what) = what {
            self.note_event(&mut inner, &what);
        }
        match m {
            CliMessage::System(s) => self.handle_system(&mut inner, s),
            CliMessage::StreamEvent(e) => {
                if e.parent_tool_use_id.is_none() {
                    self.handle_stream(&mut inner, &e.event);
                }
            }
            CliMessage::Assistant(a) => self.handle_assistant(&mut inner, a),
            CliMessage::User(u) => self.handle_user(&mut inner, u),
            CliMessage::Result(r) => self.handle_result(&mut inner, r),
            _ => {}
        }
    }

    pub(super) fn handle_assistant(&self, inner: &mut Inner, a: AssistantMessage) {
        inner.turn_calls.record(a.message.id.as_deref(), a.message.extra.get("usage"));
        let view = parse::assistant_view(&a);
        // Модель, которая на самом деле ответила (алиас, «авто» CLIProxy, смена на ходу): шапка панели
        // показывает её семейство. Субагенты (`parent_tool_use_id`) и служебные `<synthetic>` не в счёт.
        if a.parent_tool_use_id.is_none() {
            // Контекст разговора сейчас — вход последнего ответа (без события: панель читает его из состояния).
            if let Some(u) = a.message.extra.get("usage").and_then(crate::usage::TokenUsage::from_value) {
                if u.prompt() > 0 {
                    inner.state.context_tokens = Some(u.prompt());
                }
            }
            if let Some(model) = view.answered_by() {
                if inner.answer_model.as_deref() != Some(model) {
                    self.log("model", &format!("ответ от {model} (выбрана {:?}, --model {:?})", inner.state.model, self.spawn_model));
                    inner.answer_model = Some(model.to_string());
                }
                let (chosen, reported) = reported_model(inner.state.model.as_deref(), model);
                if chosen != inner.state.model || reported != inner.state.reported_model {
                    self.set_state(inner, |s| {
                        s.model = chosen;
                        s.reported_model = reported;
                    });
                }
            }
        }
        let uuid = a.uuid.clone().unwrap_or_else(new_id);
        let mut queue = std::mem::take(&mut inner.stream_queue);
        let items = inner.transcript.apply_assistant(&a.message.content, &uuid, a.parent_tool_use_id.as_deref(), &mut queue, None);
        // Неиспользованные стрим-блоки (если пришли раньше полного сообщения) остаются в очереди.
        inner.stream_queue = queue;
        for item in items {
            self.emit(SessionEvent::Item { item });
        }
        if let (Some(parent), Some(model)) = (a.parent_tool_use_id.as_deref(), view.model) {
            if let Some(item) = inner.transcript.subagent_model(parent, model) {
                self.emit(SessionEvent::Item { item });
            }
        }
        let (text, synthetic) = (&view.text, view.synthetic);
        if a.parent_tool_use_id.is_none() && !text.is_empty() && !synthetic {
            self.note_token(inner);
        }
        if a.parent_tool_use_id.is_none() && !synthetic && inner.turn.is_some() {
            for block in parse::loop_blocks(&a.message.content) {
                let hit = match block {
                    parse::LoopBlock::ToolUse { name, input } => inner.loop_guard.on_tool_call(name, input),
                    parse::LoopBlock::Text(text) => inner.loop_guard.on_text(text),
                };
                if let Some(hit) = hit {
                    self.on_loop(inner, hit);
                }
            }
        }
        // Ошибку API CLI присылает текстом от «<synthetic>»: «API Error: Stream idle timeout …».
        let api_error = view.api_error.clone();
        let exhausted = api_error.as_deref().is_some_and(|e| self.check_exhausted(inner, e, None));
        if let (Some(e), false) = (api_error.as_deref(), exhausted) {
            self.check_failover(inner, e, None);
        }
        if let Some(err) = &a.error {
            // Подпись — по маршруту модели: у `bothub/claude-…` это ошибка BotHub, а не Claude.
            let label = crate::exhaustion::route_label(crate::exhaustion::route_of(inner.state.model.as_deref()));
            if !exhausted && !self.check_exhausted(inner, err, None) {
                let text = assistant_error(err, label, inner.state.model.as_deref(), api_error.as_deref());
                self.notice(inner, NoticeLevel::Error, text);
            }
        }
        if a.parent_tool_use_id.is_none() && !text.is_empty() && !synthetic && inner.state.exhausted.is_some() {
            // Провайдер снова ответил — полоса больше не нужна.
            if !inner.hold_queue {
                inner.last_turn_inputs = None;
            }
            self.set_state(inner, |s| s.exhausted = None);
        }
        if a.parent_tool_use_id.is_none() && !text.is_empty() && !synthetic && !inner.hold_queue {
            // Модель ответила — повод сменить её больше не нужен.
            inner.failover = None;
        }
        if let Some(err) = api_error {
            self.log("turn", &format!("ошибка API: {err}"));
            self.set_state(inner, |s| {
                if let Some(t) = &mut s.turn {
                    t.error = Some(err);
                }
            });
        }
    }

    pub(super) fn handle_user(&self, inner: &mut Inner, u: UserMessage) {
        if u.is_replay == Some(true) {
            return;
        }
        let uuid = u.uuid.clone().unwrap_or_else(new_id);
        let items = inner.transcript.apply_user(&u.message.content, &uuid, false, None, None);
        self.check_results(inner, &items);
        let outage = items.iter().any(|i| {
            matches!(i, ChatItem::Tool { status: ToolStatus::Error | ToolStatus::Denied, result: Some(r), .. } if crate::classifier::is_outage(r))
        });
        for item in items {
            self.emit(SessionEvent::Item { item });
        }
        if outage {
            self.on_classifier_outage(inner);
        }
    }

    pub(super) fn handle_result(&self, inner: &mut Inner, r: ResultMessage) {
        // Блоки, чей стрим оборвался (прерывание), больше не «печатаются».
        let open: Vec<ChatItem> = inner
            .transcript
            .items
            .iter()
            .filter(|i| matches!(i, ChatItem::Assistant { streaming: true, .. }))
            .cloned()
            .collect();
        for mut item in open {
            if let ChatItem::Assistant { streaming, .. } = &mut item {
                *streaming = false;
            }
            self.upsert(inner, item);
        }
        inner.stream_queue.clear();
        inner.streamed.clear();
        let (turn_cost, total) = parse::turn_cost(r.total_cost_usd, inner.last_total_cost);
        inner.last_total_cost = total;
        // Служебный код CLI (`[ede_diagnostic] …`) — понятным текстом и с «Продолжить»; сам код —
        // в журнал сессии. Итог «ошибка» без текста — ошибка API хода, а не пустое «Ошибка:».
        let outcome = parse::result_outcome(&r, inner.state.turn.as_ref().and_then(|t| t.error.as_deref()), inner.state.model.as_deref());
        let result_error = outcome.error;
        if let Some(e) = &outcome.explained {
            self.log("turn", &format!("ошибка хода {}: {} → «{}»", r.subtype, result_error, e));
        }
        let recover = outcome.recover;
        let recover_continue = recover.as_deref() == Some("continue");
        let text = outcome.text;
        let result_id = r.uuid.clone().unwrap_or_else(new_id);
        let result_usage = r.extra.get("usage").and_then(crate::usage::TokenUsage::from_value);
        let usage = crate::usage::turn_usage(result_usage, inner.last_result_usage, inner.turn_calls.take());
        if result_usage.is_some() {
            inner.last_result_usage = result_usage;
        }
        self.shared.bus(ManagerEvent::TurnEnded { session_id: inner.state.id.clone(), is_error: r.is_error });
        if let Some(usage) = usage {
            let st = &inner.state;
            self.shared.bus(ManagerEvent::TurnUsage(crate::types::TurnUsage {
                session_id: st.id.clone(),
                sdk_session_id: st.sdk_session_id.clone(),
                project_id: st.project_id.clone(),
                model: st.model.clone(),
                result_id: result_id.clone(),
                usage,
                cost_usd: turn_cost,
                duration_ms: r.duration_ms.max(0.0) as u64,
                is_error: r.is_error,
            }));
        }
        // Служебный `/clear` — без «Готово · 0 с» в ленте (ошибку всё же показываем).
        let quiet = std::mem::take(&mut inner.quiet_turn) && !r.is_error;
        if !quiet {
            self.upsert(
                inner,
                ChatItem::Result {
                    id: result_id,
                    ts: now_iso(),
                    cost_usd: turn_cost,
                    duration_ms: r.duration_ms.max(0.0) as u64,
                    turns: r.num_turns,
                    is_error: r.is_error,
                    text,
                    recover,
                },
            );
        }
        let status = if inner.pending.is_empty() { SessionStatus::Idle } else { SessionStatus::Waiting };
        let turn_error = inner.state.turn.as_ref().and_then(|t| t.error.clone());
        let error_texts = [result_error, turn_error.unwrap_or_default()].join("\n");
        let ended = inner.turn.take();
        inner.late_inputs = ended.as_ref().map(|t| t.injected.clone()).unwrap_or_default();
        if let Some(t) = &ended {
            let now = Instant::now();
            let fmt = |x: Option<Instant>| x.map_or("—".to_string(), |x| format!("{} мс", ms(x - t.started)));
            self.log(
                "turn",
                &format!(
                    "итог {} (ошибка: {}) через {} мс; первое событие {}, первый текст {}; сообщений {}, картинок {}",
                    r.subtype,
                    r.is_error,
                    ms(now - t.started),
                    fmt(t.first_event),
                    fmt(t.first_token),
                    t.inputs.len(),
                    t.images
                ),
            );
        }
        if (r.is_error || !error_texts.trim().is_empty()) && !self.check_exhausted(inner, &error_texts, None) {
            self.check_failover(inner, &error_texts, None);
        }
        // Картинки модели не по зубам (перевод CLIProxy или провайдер): запомнить и сказать.

        let rejected = ended.as_ref().is_some_and(|t| t.images > 0) && (r.is_error || !error_texts.trim().is_empty()) && rejects_images(&error_texts);
        if rejected {
            let model = inner.state.model.clone().unwrap_or_else(|| "по умолчанию".into());
            self.log("turn", &format!("модель {model} не приняла картинки"));
            self.notice(
                inner,
                NoticeLevel::Error,
                format!("Модель {model} не принимает картинки через CLIProxy. Отправьте сообщение без них или смените модель (Claude, GPT, Gemini картинки видят)."),
            );
        }
        if inner.hold_queue || inner.state.exhausted.is_some() || inner.state.loop_alert.is_some() || inner.failover.is_some() {
            // Ход сорван исчерпанным провайдером — его сообщения можно повторить на другой модели.
            inner.last_turn_inputs = ended.map(|t| t.inputs);
        }
        self.set_state(inner, |s| {
            s.status = status;
            s.cost_usd += turn_cost;
            s.turn = None;
            if rejected {
                s.images_rejected_by = s.model.clone();
            }
        });
        if let Some(sid) = &inner.state.sdk_session_id {
            self.shared.store.touch(sid);
        }
        // Claude мог создать ветки, закоммитить или поправить заметки.
        self.shared.bus(ManagerEvent::TasksChanged { project: inner.state.project_id.clone() });
        self.flush_queue(inner);
        let broken = recover_continue || (r.is_error && crate::turn_error::transient(&error_texts));
        if !r.is_error && r.subtype == "success" {
            inner.auto_continued = 0;
        }
        self.auto_continue(inner, broken);
    }

    pub(super) fn handle_system(&self, inner: &mut Inner, m: SystemMessage) {
        match m.subtype.as_str() {
            "init" => {
                let Some(session_id) = m.session_id.clone() else { return };
                let first = inner.state.sdk_session_id.as_deref() != Some(session_id.as_str());
                // После `/clear` тот же процесс и тот же чат, id разговора новый, контекст пуст.
                let cleared = first && std::mem::take(&mut inner.clearing);
                if first {
                    // По этой строке удаление чата находит журналы сессии (`chats.rs` в desk-server).
                    self.log("init", &format!("сессия CLI {session_id}"));
                }
                self.shared.live_sdk.lock().unwrap().insert(self.id.clone(), session_id.clone());
                let mode = m.mode();
                if let Some(model) = &m.model {
                    if inner.init_model.as_deref() != Some(model.as_str()) {
                        self.log("model", &format!("init: CLI работает на {model} (выбрана {:?}, --model {:?})", inner.state.model, self.spawn_model));
                    }
                    inner.init_model = Some(model.clone());
                }
                let (init_model, init_reported) = match &m.model {
                    Some(model) => {
                        let (c, r) = reported_model(inner.state.model.as_deref(), model);
                        (c, r.or_else(|| inner.state.reported_model.clone()))
                    }
                    None => (inner.state.model.clone(), inner.state.reported_model.clone()),
                };
                self.set_state(inner, |s| {
                    s.sdk_session_id = Some(session_id.clone());
                    if cleared {
                        s.context_tokens = None;
                    }
                    s.model = init_model;
                    s.reported_model = init_reported;
                    if mode.is_some() {
                        s.permission_mode = mode;
                    }
                    if let Some(servers) = &m.mcp_servers {
                        s.mcp = servers.iter().map(|x| McpStatus { name: x.name.clone(), status: x.status.clone() }).collect();
                    }
                });
                if first {
                    let st = &inner.state;
                    self.shared.store.remember(NewStoredSession {
                        sdk_session_id: session_id,
                        project_id: st.project_id.clone(),
                        task_key: st.task_key.clone(),
                        cwd: Some(st.cwd.clone()),
                        coordinator: st.coordinator.then_some(true),
                        title: st.title.clone(),
                    });
                    self.shared.bus(ManagerEvent::SessionsChanged);
                }
            }
            "status" => {
                if let Some(mode) = m.mode() {
                    self.set_state(inner, |s| s.permission_mode = Some(mode));
                }
                // Сжатие — строкой в полосе хода, не сообщением в ленте.
                if m.status_str() == Some("compacting") {
                    self.set_state(inner, |s| {
                        if let Some(t) = &mut s.turn {
                            t.compacting = true;
                        }
                    });
                }
            }
            "compact_boundary" => {
                self.set_state(inner, |s| {
                    s.compactions += 1;
                    s.context_tokens = None;
                    if let Some(t) = &mut s.turn {
                        t.compacting = false;
                    }
                });
            }
            "api_retry" => {
                let (err, full, status) = parse::retry_error(&m);
                if self.check_exhausted(inner, &full, status) {
                    return;
                }
                self.check_failover(inner, &full, status);
                if let Some(t) = crate::failover::on_retry(status, &err, m.attempt.unwrap_or(0), self.shared.failover_retries, inner.state.model.as_deref()) {
                    self.raise_failover(inner, t);
                }
                let label = crate::exhaustion::route_label(crate::exhaustion::route_of(inner.state.model.as_deref()));
                let why = error_text(&err, label).unwrap_or(err.clone());
                let retry = parse::retry_info(&m, why.clone(), now_iso());
                self.log("retry", &parse::retry_log(&retry));
                self.set_state(inner, |s| {
                    if let Some(t) = &mut s.turn {
                        t.retry = Some(retry);
                    }
                });
                self.notice(
                    inner,
                    NoticeLevel::Info,
                    format!("Повтор запроса к API ({}/{}): {why}", m.attempt.unwrap_or(0), m.max_retries.unwrap_or(0)),
                );
            }
            // Субагент запущен: id задачи (он же agentId) и фон — для карточки и подписи разрешений.
            "task_started" => {
                let Some(tool_use_id) = m.tool_use_id.clone() else { return };
                let (task_id, background) = parse::task_started(&m);
                if let Some(item) = inner.transcript.update_subagent(&tool_use_id, |s| {
                    if s.agent_id.is_none() {
                        s.agent_id = task_id;
                    }
                    s.background |= background;
                }) {
                    self.emit(SessionEvent::Item { item });
                }
            }
            // Фоновый субагент закончил: итог — его ответ (или краткая сводка CLI).
            "task_notification" => {
                let Some(tool_use_id) = m.tool_use_id.clone() else { return };
                let (ok, result) = parse::task_finished(&m);
                if let Some(item) = inner.transcript.finish_subagent(&tool_use_id, ok, result, None) {
                    self.emit(SessionEvent::Item { item });
                }
            }
            "permission_denied" => {
                let tool_use_id = m.tool_use_id.clone().unwrap_or_default();
                let message = m.message.clone().unwrap_or_default();
                let cause = parse::deny_cause(&m);
                match inner.transcript.find(&tool_use_id).cloned() {
                    Some(ChatItem::Tool { id, ts, name, input, parent_id, subagent, .. }) => self.upsert(
                        inner,
                        ChatItem::Tool { id, ts, name, input, status: ToolStatus::Denied, result: Some(message), parent_id, end_ts: Some(now_iso()), subagent },
                    ),
                    _ => {
                        let why = m.decision_reason.clone().unwrap_or(message);
                        self.notice(inner, NoticeLevel::Info, format!("Отказано: {}. {why}", m.tool_name.clone().unwrap_or_default()));
                    }
                }
                match cause {
                    parse::DenyCause::Outage => self.on_classifier_outage(inner),
                    parse::DenyCause::SafetyCheck => self.on_safety_check(inner, m.decision_reason.as_deref().unwrap_or_default()),
                    parse::DenyCause::Other => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_stream(&self, inner: &mut Inner, event: &Value) {
        match parse::stream_step(event) {
            parse::StreamStep::MessageStart(id) => {
                inner.stream_message_id = id.unwrap_or_else(new_id);
                inner.streamed.clear();
            }
            parse::StreamStep::TextStart(index) => {
                let id = format!("s:{}:{index}", inner.stream_message_id);
                inner.streamed.insert(index, id.clone());
                inner.stream_queue.push_back(id.clone());
                self.upsert(inner, ChatItem::Assistant { id, ts: now_iso(), text: String::new(), streaming: true, parent_id: None });
            }
            parse::StreamStep::ToolStart { id, name } => {
                self.upsert(
                    inner,
                    ChatItem::Tool {
                        id,
                        ts: now_iso(),
                        name,
                        input: Value::Null,
                        status: ToolStatus::Running,
                        result: None,
                        parent_id: None,
                        end_ts: None,
                        subagent: None,
                    },
                );
            }
            parse::StreamStep::Delta { index, token, text } => {
                if token {
                    self.note_token(inner);
                }
                let Some(text) = text else { return };
                let Some(id) = inner.streamed.get(&index).cloned() else { return };
                if let Some(ChatItem::Assistant { text: t, .. }) = inner.transcript.find_mut(&id) {
                    t.push_str(&text);
                    self.emit(SessionEvent::Delta { id, text });
                }
            }
            parse::StreamStep::Other => {}
        }
    }
}
