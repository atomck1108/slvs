//! Управляющие запросы CLI (`can_use_tool`, `hook_callback`), карточки разрешений, режимы разрешений.

use super::*;

/// Запрос разрешения целиком для того, кто решает (куратор доски): команда Bash полностью,
/// у остальных — вход инструмента JSON (обрезано до 2000 знаков).
/// Не больше `max` знаков, обрезка по пробелу (если он недалеко) и с «…»: «cd /home/…» не рвётся посреди слова.
pub(super) fn clip_words(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    let cut = match head.rfind(char::is_whitespace) {
        Some(i) if head[..i].chars().count() >= max * 2 / 3 => &head[..i],
        _ => head.as_str(),
    };
    format!("{}…", cut.trim_end())
}

pub(super) fn permission_detail(tool_name: &str, input: &Map<String, Value>) -> String {
    let text = match (tool_name, input.get("command")) {
        ("Bash", Some(Value::String(c))) => c.clone(),
        _ => serde_json::to_string(input).unwrap_or_default(),
    };
    crate::session_log::clip(&text, 2000).to_string()
}

/// Доски agtx больше нет: её MCP мог остаться в настройках Claude Code владельца — вызовы
/// `mcp__agtx__*` отсекаются до вызова (доска проекта — `mcp__slvs__…`).
pub fn agtx_guard(input: &Value) -> Value {
    if input.get("hook_event_name").and_then(Value::as_str) != Some("PreToolUse") {
        return json!({});
    }
    let tool = input.get("tool_name").and_then(Value::as_str).unwrap_or("");
    if tool.starts_with("mcp__agtx__") {
        return pre_tool_use_deny("Доски agtx больше нет: задачи проекта — на доске S.L.V.S. (инструменты mcp__slvs__…).");
    }
    json!({})
}

impl DeskSession {
    pub(super) fn respond(&self, request_id: &str, result: PermissionResult) {
        let value = serde_json::to_value(result).unwrap_or(Value::Null);
        if let Err(e) = self.process.write(&control_success(request_id, value)) {
            tracing::debug!("ответ на can_use_tool не отправлен: {e}");
        }
    }

    /// Ответ на карточку разрешения или вопрос (`requestId` — id карточки).
    pub fn answer(&self, request_id: &str, answer: PermissionAnswer) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let Some(pending) = inner.pending.remove(request_id) else { bail!("Запрос уже обработан") };
        inner.last_activity = Instant::now();
        let result = match answer {
            PermissionAnswer::Allow { remember, answers, mode } => {
                let mut updated: Vec<Value> = Vec::new();
                if remember == Some(true) {
                    // Своё правило панели (по проекту, переживает сессии) плюс правило Claude Code, если он его предложил.
                    let saved = self.shared.rules.remember(&inner.state.project_id, &pending.tool_name, &pending.input);
                    if !saved.is_empty() {
                        self.notice(&mut inner, NoticeLevel::Info, format!("Запомнено для проекта: {}", saved.join(", ")));
                    }
                    if let Some(s) = &pending.suggestions {
                        updated.extend(s.iter().cloned());
                    }
                }
                if let Some(mode) = mode {
                    updated.push(json!({ "type": "setMode", "mode": mode, "destination": "session" }));
                }
                let mut input = pending.input.clone();
                if let Some(answers) = answers {
                    input.insert("answers".into(), Value::Object(answers));
                }
                self.mark_permission(&mut inner, request_id, PermissionStatus::Allowed);
                if let Some(mode) = mode {
                    self.set_state(&mut inner, |s| s.permission_mode = Some(mode));
                }
                PermissionResult::Allow {
                    updated_input: input,
                    updated_permissions: (!updated.is_empty()).then_some(updated),
                    tool_use_id: None,
                }
            }
            PermissionAnswer::Deny { message } => {
                let message = message.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
                self.mark_permission(&mut inner, request_id, PermissionStatus::Denied);
                PermissionResult::deny(message.unwrap_or_else(|| "Пользователь отклонил это действие.".into()))
            }
        };
        self.respond(&pending.control_request_id, result.with_tool_use_id(pending.tool_use_id));
        // Владелец решил карточку, ради которой сессию переводили в `default`: обратно в авто.
        if pending.safety {
            self.restore_after_safety(&mut inner);
        }
        let status = if inner.pending.is_empty() { SessionStatus::Running } else { SessionStatus::Waiting };
        self.set_status(&mut inner, status);
        Ok(())
    }

    pub async fn set_mode(&self, mode: PermissionModeName) -> anyhow::Result<()> {
        self.process.request(json!({ "subtype": "set_permission_mode", "mode": mode })).await?;
        let mut inner = self.inner.lock().unwrap();
        // Владелец снова выбрал режим сам: следующий сбой классификатора снова обработается.
        inner.classifier_outage = false;
        inner.safety_restore = None;
        self.set_state(&mut inner, |s| s.permission_mode = Some(mode));
        Ok(())
    }

    /// Проверка безопасности Claude Code (`decision_reason_type: "safetyCheck"`: удаление рабочей папки
    /// или её родителя, цель `rm`, известная только при запуске, и т. п.) в авто-режиме отказывает
    /// молча: спросить человека CLI там не умеет, до `can_use_tool` панели дело не доходит. В обычном
    /// режиме тот же вызов приходит панели запросом — правила проекта и карточка владельцу. Поэтому:
    /// сессия на время переходит в `default`, модели — записка (повторить, только если просил сам
    /// пользователь), владельцу — заметка; авто возвращается после его решения или нового сообщения.
    pub(super) fn on_safety_check(&self, inner: &mut Inner, reason: &str) {
        if inner.safety_restore.is_some() || inner.classifier_outage || inner.state.permission_mode != Some(PermissionModeName::Auto) {
            return;
        }
        self.log("permission", &format!("проверка безопасности CLI отказала в авто-режиме без вопроса ({reason}): временно default"));
        if !self.request_mode(inner, PermissionModeName::Default) {
            return;
        }
        inner.safety_restore = Some(PermissionModeName::Auto);
        self.notice(inner, NoticeLevel::Info, crate::classifier::safety_notice(reason));
        let note = UserInput::build(crate::classifier::SAFETY_MODEL_NOTE, None, &[]);
        if let Err(e) = self.process.write(&user_message(note.content())) {
            tracing::debug!("записка о проверке безопасности не отправлена: {e}");
            return;
        }
        // CLI часто отвечает на записку отдельным ходом: тогда панель откроет его заново (`reopen_late_turn`).
        if let Some(t) = inner.turn.as_mut() {
            t.injected.push(note);
        } else {
            inner.late_inputs.push(note);
        }
    }

    /// Вернуть режим, из которого `on_safety_check` временно увёл сессию (если владелец не сменил его сам).
    pub(super) fn restore_after_safety(&self, inner: &mut Inner) {
        let Some(mode) = inner.safety_restore.take() else { return };
        if inner.state.permission_mode == Some(PermissionModeName::Default) {
            self.log("permission", &format!("решение владельца получено: обратно в {}", mode.as_str()));
            self.request_mode(inner, mode);
        }
    }

    /// `set_permission_mode` без ожидания ответа (из-под замка `inner`); `false` — не отправлен.
    pub(super) fn request_mode(&self, inner: &mut Inner, mode: PermissionModeName) -> bool {
        match self.process.start_request(json!({ "subtype": "set_permission_mode", "mode": mode })) {
            Ok(pending) => {
                tokio::spawn(async move {
                    if let Err(e) = pending.wait().await {
                        tracing::warn!("set_permission_mode {}: {e:#}", mode.as_str());
                    }
                });
                self.set_state(inner, |s| s.permission_mode = Some(mode));
                true
            }
            Err(e) => {
                tracing::warn!("set_permission_mode {} не отправлен: {e:#}", mode.as_str());
                false
            }
        }
    }

    /// CLI в авто-режиме отказал из-за недоступного классификатора (`crate::classifier`). Один раз:
    /// переводим сессию в `default` (дальше вызовы идут через `can_use_tool`: правила проекта или
    /// карточка), пишем заметку в чат и служебную записку модели, чтобы она не повторяла вызов вслепую.
    pub(super) fn on_classifier_outage(&self, inner: &mut Inner) {
        if inner.classifier_outage {
            return;
        }
        inner.classifier_outage = true;
        tracing::warn!("сессия {}: классификатор авто-режима недоступен, переход в default", self.id);
        match self.process.start_request(json!({ "subtype": "set_permission_mode", "mode": PermissionModeName::Default })) {
            Ok(pending) => {
                tokio::spawn(async move {
                    if let Err(e) = pending.wait().await {
                        tracing::warn!("set_permission_mode default: {e:#}");
                    }
                });
                self.set_state(inner, |s| s.permission_mode = Some(PermissionModeName::Default));
            }
            Err(e) => tracing::warn!("set_permission_mode default не отправлен: {e:#}"),
        }
        self.notice(inner, NoticeLevel::Info, crate::classifier::NOTICE);
        if let Err(e) = self.process.write(&user_message(json!([{ "type": "text", "text": crate::classifier::MODEL_NOTE }]))) {
            tracing::debug!("записка о классификаторе не отправлена: {e}");
        }
    }

    pub(super) fn mark_permission(&self, inner: &mut Inner, id: &str, status: PermissionStatus) {
        if let Some(ChatItem::Permission { .. }) = inner.transcript.find(id) {
            let mut item = inner.transcript.find(id).cloned().unwrap();
            if let ChatItem::Permission { status: s, .. } = &mut item {
                *s = status;
            }
            self.upsert(inner, item);
        }
        if status != PermissionStatus::Pending {
            self.shared.bus(ManagerEvent::PermissionResolved { session_id: self.id.clone(), request_id: id.to_string(), status });
        }
    }

    pub(super) fn on_control_request(self: &Arc<Self>, req: ControlRequestEnvelope) {
        match req.typed() {
            Ok(IncomingRequest::CanUseTool(r)) => self.can_use_tool(&req.request_id, r),
            Ok(IncomingRequest::HookCallback(r)) => {
                let s = self.clone();
                let request_id = req.request_id.clone();
                tokio::spawn(async move {
                    let reply = match s.hook_callback(r).await {
                        Ok(v) => control_success(&request_id, v),
                        Err(e) => control_error(&request_id, &format!("{e:#}")),
                    };
                    let _ = s.process.write(&reply);
                });
            }
            Ok(IncomingRequest::Other) => {
                let _ = self
                    .process
                    .write(&control_error(&req.request_id, &format!("Unsupported control request subtype: {}", req.subtype())));
            }
            Err(e) => {
                let _ = self.process.write(&control_error(&req.request_id, &format!("Bad control request: {e}")));
            }
        }
    }

    pub(super) async fn hook_callback(&self, r: HookCallbackRequest) -> anyhow::Result<Value> {
        if r.callback_id != HOOK_ID {
            bail!("No hook callback found for ID: {}", r.callback_id);
        }
        if let Some(deny) = self.hard_deny_hook(&r.input) {
            return Ok(deny);
        }
        if let Some(deny) = self.loop_block(&r.input) {
            return Ok(deny);
        }
        Ok(agtx_guard(&r.input))
    }

    /// Хук PreToolUse: катастрофическая команда — отказ без карточки, в любом режиме (`hard_deny`).
    pub(super) fn hard_deny_hook(&self, input: &Value) -> Option<Value> {
        if input.get("hook_event_name").and_then(Value::as_str) != Some("PreToolUse") {
            return None;
        }
        let tool = input.get("tool_name").and_then(Value::as_str).unwrap_or("");
        let tool_input = input.get("tool_input")?;
        let hook_cwd = input.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        if let Some(c) = &hook_cwd {
            self.inner.lock().unwrap().shell_cwd.note(input.get("tool_use_id").and_then(Value::as_str), c);
        }
        let cwd = hook_cwd.or_else(|| Some(PathBuf::from(&self.inner.lock().unwrap().state.cwd)));
        let hit = crate::hard_deny::check_tool(tool, tool_input, cwd.as_deref())?;
        let mut inner = self.inner.lock().unwrap();
        self.hard_denied(&mut inner, &hit);
        Some(pre_tool_use_deny(crate::hard_deny::MODEL_MESSAGE))
    }

    /// Журнал и заметка владельцу о запрещённой команде.
    pub(super) fn hard_denied(&self, inner: &mut Inner, hit: &str) {
        self.log("hard-deny", &format!("запрещено навсегда: {hit}"));
        tracing::warn!("сессия {}: жёсткий запрет: {hit}", inner.state.id);
        self.notice(inner, NoticeLevel::Error, format!("S.L.V.S. запретила команду: {hit}. Такие команды не выполняются никогда, даже с разрешения."));
    }

    pub(super) fn can_use_tool(&self, control_request_id: &str, r: CanUseToolRequest) {
        let mut inner = self.inner.lock().unwrap();
        inner.last_activity = Instant::now();
        // Жёсткий запрет — первым: ни правила, ни карточка его не обходят (`hard_deny`).
        if let Some(hit) = crate::hard_deny::check_tool(&r.tool_name, &Value::Object(r.input.clone()), Some(Path::new(&inner.state.cwd))) {
            self.hard_denied(&mut inner, &hit);
            self.respond(control_request_id, PermissionResult::deny(crate::hard_deny::MODEL_MESSAGE).with_tool_use_id(r.tool_use_id.clone()));
            return;
        }
        // Повтор вызова, который проверка безопасности CLI отклонила в авто-режиме (у запроса есть её
        // причина): решает только владелец — ни правила, ни автономия проекта, ни куратор.
        let safety = inner.safety_restore.is_some() && r.decision_reason.as_deref().is_some_and(|s| !s.trim().is_empty());
        // «Разрешать всегда» панели: такие вызовы проходят без карточки.
        // Плюс режим проекта «в рамках проекта — без вопросов» (crate::autonomy).
        // Правила автономии — от текущей папки оболочки этого вызова (хук PreToolUse пришёл раньше).
        let trusted = self.trusted.at(inner.shell_cwd.take(r.tool_use_id.as_deref()).as_deref());
        if !safety && (self.shared.rules.is_allowed(&inner.state.project_id, &r.tool_name, &r.input) || trusted.allows(&r.tool_name, &r.input)) {
            self.respond(control_request_id, PermissionResult::allow(r.input.clone()).with_tool_use_id(r.tool_use_id.clone()));
            return;
        }
        let id = new_id();
        let can_remember = r.permission_suggestions.as_ref().is_some_and(|s| !s.is_empty()) && r.suppress_always_allow_rule != Some(true);
        let item = ChatItem::Permission {
            id: id.clone(),
            ts: now_iso(),
            tool_name: r.tool_name.clone(),
            tool_use_id: r.tool_use_id.clone(),
            input: Value::Object(r.input.clone()),
            title: r.title.clone(),
            description: r.description.clone(),
            reason: r.decision_reason.clone(),
            can_remember,
            remember_label: remember_preview(&r.tool_name, &r.input),
            default_to_no: r.default_to_no.unwrap_or(false),
            questions: if r.tool_name == "AskUserQuestion" { parse_questions(&r.input) } else { None },
            status: PermissionStatus::Pending,
            subagent: inner.transcript.subagent_label(r.tool_use_id.as_deref(), r.agent_id.as_deref()),
        };
        inner.pending.insert(
            id.clone(),
            PendingPermission {
                control_request_id: control_request_id.to_string(),
                tool_name: r.tool_name.clone(),
                input: r.input.clone(),
                suggestions: r.permission_suggestions.clone(),
                tool_use_id: r.tool_use_id.clone(),
                safety,
            },
        );
        self.upsert(&mut inner, item);
        self.set_status(&mut inner, SessionStatus::Waiting);
        let dangerous = safety || trusted.verdict(&r.tool_name, &r.input) == crate::autonomy::Verdict::Danger;
        self.notify_waiting(&inner.state, &id, &r, dangerous, can_remember);
    }

    /// CLI отозвал запрос (`control_cancel_request`): карточка — «отменено».
    pub(super) fn on_cancel(&self, control_request_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Some(id) = inner.pending.iter().find(|(_, p)| p.control_request_id == control_request_id).map(|(id, _)| id.clone())
        else {
            return;
        };
        let p = inner.pending.remove(&id).unwrap();
        self.mark_permission(&mut inner, &id, PermissionStatus::Cancelled);
        self.respond(control_request_id, PermissionResult::deny("Запрос отменён").with_tool_use_id(p.tool_use_id));
        self.settle_status(&mut inner);
    }

    /// Push на телефон: Claude ждёт разрешения или ответа на вопрос.
    pub(super) fn notify_waiting(&self, state: &SessionState, request_id: &str, r: &CanUseToolRequest, dangerous: bool, can_remember: bool) {
        let (tool_name, input) = (r.tool_name.as_str(), &r.input);
        let remember_label = remember_preview(tool_name, input);
        let str_of = |v: Option<&Value>| match v {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let what = match tool_name {
            "AskUserQuestion" => {
                let q = input.get("questions").and_then(|q| q.get(0)).and_then(|q| q.get("question"));
                format!("вопрос: {}", str_of(q))
            }
            "ExitPlanMode" => "план на одобрение".to_string(),
            "Bash" => format!("Bash: {}", clip_words(&str_of(input.get("command")), 120)),
            _ => match input.get("file_path") {
                Some(Value::String(p)) => format!("{tool_name}: {p}"),
                _ => tool_name.to_string(),
            },
        };
        let enc = |s: &str| crate::uploads::encode_uri_component(s);
        let url = crate::ext::task_link(&state.project_id, state.task_key.as_deref()).unwrap_or_else(|| match (&*state.project_id, &state.task_key) {
            (p, Some(t)) => format!("#/p/{p}/t/{}", enc(t)),
            (p, None) => format!("#/p/{p}"),
        });
        self.shared.bus(ManagerEvent::PermissionWaiting {
            session_id: self.id.clone(),
            project_id: state.project_id.clone(),
            task_key: state.task_key.clone(),
            session_title: state.title.clone(),
            what,
            url,
            tag: format!("perm:{}", self.id),
            request_id: request_id.to_string(),
            tool_name: tool_name.to_string(),
            model: state.model.clone(),
            dangerous,
            detail: permission_detail(tool_name, input),
            input: Value::Object(input.clone()),
            reason: r.decision_reason.clone().filter(|s| !s.trim().is_empty()),
            blocked_path: r.blocked_path.clone().filter(|s| !s.trim().is_empty()),
            can_remember: can_remember || remember_label.as_ref().is_some_and(|l| !l.is_empty()),
            remember_label: remember_label.unwrap_or_default(),
        });
    }
}
