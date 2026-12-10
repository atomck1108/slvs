//! Жизненный цикл процесса: запуск `claude`, чтение вывода, выход, смена модели, повтор, прерывание, закрытие.

use super::*;

/// `disallowedTools` сессии: общие плюс запреты для моделей не из подписки Claude.
pub(crate) fn disallowed_for(setup: &ClaudeSetup, model: Option<&str>) -> Vec<String> {
    let mut out = setup.disallowed_tools.clone();
    if !crate::model_env::is_claude_subscription(model) {
        for t in &setup.non_claude_disallowed_tools {
            if !out.contains(t) {
                out.push(t.clone());
            }
        }
    }
    out
}

impl DeskSession {

    /// Запускает `claude` и начинает читать его вывод.
    pub fn start(shared: Arc<Shared>, opts: SessionOptions, setup: ClaudeSetup) -> anyhow::Result<Arc<DeskSession>> {
        let id = new_id();
        let uploads_dir = shared.uploads.ensure_dir(&opts.project_id)?;
        let model = opts.model.clone().or_else(|| opts.launch.default_model.clone()).or_else(|| shared.default_model.clone());
        let mut additional: Vec<PathBuf> = setup.additional_directories.iter().map(PathBuf::from).collect();
        // Папка вложений проекта: Claude читает приложенные файлы без карточки разрешения.
        if !additional.contains(&uploads_dir) {
            additional.push(uploads_dir.clone());
        }
        let trusted = if setup.trusted_roots.is_empty() {
            crate::autonomy::Trusted::default()
        } else {
            let mut roots = setup.trusted_roots.clone();
            roots.push(uploads_dir.to_string_lossy().into_owned());
            crate::autonomy::Trusted::new(&roots, std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default())
                .with_read_only(&setup.read_only_roots)
                .with_git_merge(setup.git_merge.unwrap_or(true))
                .with_doubtful(setup.trust_doubtful)
        };
        let permission_mode = crate::autonomy::launch_mode(opts.permission_mode, trusted.enabled());
        let args = CliArgs {
            model: model.clone(),
            resume: opts.resume.clone(),
            permission_mode,
            allowed_tools: setup.allowed_tools.clone(),
            disallowed_tools: disallowed_for(&setup, model.as_deref()),
            additional_directories: additional,
            mcp_configs: setup.mcp_configs.iter().map(PathBuf::from).collect(),
            effort: setup.effort.clone(),
            settings: setup.settings.clone(),
        };
        let mut env = opts.launch.env.as_ref().unwrap_or(&shared.env).resolve()?;
        // Пределы вывода и сжатия от панели (куратор и агенты доски): заданное владельцем остаётся.
        for (k, v) in &setup.env {
            if !env.iter().any(|(name, _)| name == k) {
                env.push((k.clone(), v.clone()));
            }
        }
        // Модель не из подписки: фоновые вызовы, алиасы и субагенты CLI — на неё же (заданное владельцем не трогаем).
        let slots = crate::model_env::apply_slot_env(&mut env, model.as_deref());
        // Без выбранной модели — Opus, как `claude` в терминале с подпиской (через CLIProxy CLI взял бы Sonnet).
        let default_opus = crate::model_env::apply_default_model(&mut env, model.as_deref());
        // Модель сессии — выбранная: слот алиаса, указывающий мимо подписки, её не перебивает.
        let unpinned = crate::model_env::unpin_main_slot(&mut env, model.as_deref());
        let launch_env_models: Vec<(String, String)> =
            env.iter().filter(|(k, _)| k == "ANTHROPIC_MODEL" || crate::model_env::SLOT_VARS.contains(&k.as_str())).cloned().collect();
        let log = shared.logs_dir.as_ref().map(|d| SessionLog::open(d, &id)).unwrap_or_else(SessionLog::disabled);
        let executable = crate::manager::usable_claude(&opts.launch.executable.clone().unwrap_or_else(|| shared.executable.clone()))
            .inspect_err(|e| log.write("spawn", &format!("не запустился: {e:#}")))?;
        let cli_args = args.to_args();
        let mut names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        names.sort_unstable();
        let base_url = env.iter().find(|(k, _)| k == "ANTHROPIC_BASE_URL").map(|(_, v)| v.as_str()).unwrap_or("—");
        log.write(
            "spawn",
            &format!(
                "сессия {id}, проект {}, задача {:?}, модель {:?}, режим {:?}, продолжение {:?}\n{} {}\ncwd {}\nANTHROPIC_BASE_URL {base_url}\nокружение (имена): {}",
                opts.project_id,
                opts.task_key,
                model,
                permission_mode,
                opts.resume,
                executable.display(),
                cli_args.join(" "),
                setup.cwd,
                names.join(" ")
            ),
        );
        if !slots.is_empty() {
            log.write("spawn", &format!("слоты модели {:?}: {}", model, slots.join(" ")));
        }
        if let Some((k, v)) = &unpinned {
            log.write("spawn", &format!("убран {k}={v}: перебил бы выбранную модель {model:?}"));
        }
        log.write("spawn", &format!("модель: --model {:?}, переменные модели: {}", model, crate::model_env::model_vars(&launch_env_models)));
        if default_opus {
            log.write("spawn", &format!("модель не выбрана: ANTHROPIC_MODEL={}", crate::model_env::DEFAULT_MODEL_ALIAS));
        }
        let (process, rx) = CliProcess::spawn(SpawnOptions { executable, args: cli_args, cwd: PathBuf::from(&setup.cwd), env, log: log.clone(), limits: setup.limits.clone() })
            .inspect_err(|e| log.write("spawn", &format!("не запустился: {e:#}")))?;
        tracing::info!(
            "сессия {id}: claude запущен (проект {}, модель {:?}), журнал {}",
            opts.project_id,
            model,
            log.path().map(|p| p.display().to_string()).unwrap_or_else(|| "—".into())
        );

        let mut transcript = Transcript::new();
        for item in opts.history {
            transcript.upsert(item);
        }
        if opts.resume.is_some() {
            transcript.notice(NoticeLevel::Info, "Сессия продолжена: Claude помнит разговор выше.");
        }
        if let Some(prev) = &opts.rolled_from {
            let why = opts.rolled_why.as_deref().unwrap_or("разговор слишком большой");
            log.write("spawn", &format!("новый разговор вместо --resume {prev}: {why}"));
            transcript.notice(
                NoticeLevel::Info,
                format!("Разговор не продолжен целиком: {why}. Начат новый с передачей дел; прежняя часть — в старых чатах."),
            );
        }
        let state = SessionState {
            id: id.clone(),
            sdk_session_id: opts.resume.clone(),
            project_id: opts.project_id,
            task_key: opts.task_key,
            coordinator: opts.coordinator,
            title: opts.title.clone(),
            status: SessionStatus::Idle,
            permission_mode,
            model: model.clone(),
            cwd: setup.cwd.clone(),
            cost_usd: 0.0,
            created_at: now_iso(),
            mcp: Vec::new(),
            error: None,
            turn: None,
            images_rejected_by: None,
            reported_model: None,
            exhausted: None,
            loop_alert: None,
            context_tokens: None,
            compactions: 0,
            launch_model: model.clone(),
            rolled_from: opts.rolled_from.clone(),
        };
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let session = Arc::new(DeskSession {
            id,
            shared,
            trusted,
            inner: Mutex::new(Inner {
                state,
                transcript,
                pending: HashMap::new(),
                streamed: HashMap::new(),
                stream_queue: VecDeque::new(),
                stream_message_id: String::new(),
                last_total_cost: 0.0,
                turn_calls: Default::default(),
                last_result_usage: None,
                last_activity: Instant::now(),
                classifier_outage: false,
                safety_restore: None,
                exhausted_interrupted: false,
                clearing: false,
                clear_hold: false,
                quiet_turn: false,
                owner_interrupted: false,
                auto_continued: 0,
                failover: None,
                loop_guard: Default::default(),
                loop_blocked: false,
                loop_interrupted: false,
                turn: None,
                queue: Vec::new(),
                hold_queue: false,
                late_inputs: Vec::new(),
                last_turn_inputs: None,
                activity_sent: None,
                handoff: opts.handoff.clone(),
                init_model: None,
                answer_model: None,
                shell_cwd: Default::default(),
            }),
            events,
            process,
            spawn_model: model.clone(),
            launch_env_models,
            resumed_from: opts.resume.clone(),
        });

        // initialize: хук PreToolUse (петля, прежняя доска agtx), текст к системному промпту, заголовок.
        let mut hooks = Map::new();
        // `Bash` — жёсткий запрет катастрофических команд (`hard_deny`): хук зовётся в любом режиме разрешений.
        hooks.insert(
            "PreToolUse".into(),
            json!([hook_matcher("mcp__agtx__.*", &[HOOK_ID]), hook_matcher("mcp__slvs__.*", &[HOOK_ID]), hook_matcher("Bash", &[HOOK_ID])]),
        );
        let init = InitializeRequest {
            hooks: Some(hooks),
            append_system_prompt: Some(setup.append.clone()),
            title: if opts.resume.is_some() { None } else { Some(opts.title) },
        };
        let mut init = serde_json::to_value(init)?;
        init["subtype"] = json!("initialize");
        // Пишется сразу, до любых сообщений пользователя; ответ ждём в фоне.
        let pending = session.process.start_request(init)?;
        let s = session.clone();
        tokio::spawn(async move {
            if let Err(e) = pending.wait().await {
                tracing::warn!("initialize: {e:#}");
                let mut inner = s.inner.lock().unwrap();
                if !matches!(inner.state.status, SessionStatus::Closed | SessionStatus::Error) {
                    s.notice(&mut inner, NoticeLevel::Error, format!("Claude Code не принял initialize: {e:#}"));
                }
            }
        });
        tokio::spawn(session.clone().pump(rx));
        Ok(session)
    }

    /// Дождаться, пока ход закроется (после `interrupt`), не дольше 10 с. Ход снимается под замком
    /// вместе с событием сессии, поэтому ждём события и проверяем; подписка — до проверки, так что
    /// событие между ними не теряется.
    async fn wait_turn_closed(&self) {
        let mut rx = self.events.subscribe();
        let closed = async {
            while self.inner.lock().unwrap().turn.is_some() {
                if let Err(broadcast::error::RecvError::Closed) = rx.recv().await {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), closed).await;
    }

    /// Зависший ход: прервать, сменить модель и отправить заново то, что модель так и не ответила
    /// (сообщения этого хода и очередь), одним сообщением. Возвращает, сколько сообщений ушло.
    pub async fn retry_with_model(&self, model: Option<String>) -> anyhow::Result<usize> {
        let busy = {
            let mut inner = self.inner.lock().unwrap();
            if Self::finished(&inner) {
                bail!("Сессия завершена");
            }
            // После хода, сорванного исчерпанным провайдером, его сообщения ждут в `last_turn_inputs`.
            // То же после хода, прерванного защитой от петли.
            let exhausted = (inner.state.exhausted.is_some() || inner.state.loop_alert.is_some() || inner.failover.is_some()) && inner.last_turn_inputs.is_some();
            if inner.turn.is_none() && inner.queue.is_empty() && !exhausted {
                bail!("Нечего повторять: модель уже ответила");
            }
            inner.hold_queue = true;
            inner.turn.is_some()
        };
        self.log("retry", &format!("сменить модель на {model:?} и повторить"));
        let result = async {
            if busy {
                if let Err(e) = self.interrupt().await {
                    self.log("retry", &format!("interrupt: {e:#}"));
                }
                // Ход закрывается своим `result`; ждём его недолго.
                self.wait_turn_closed().await;
            }
            self.set_model(model.clone()).await
        }
        .await;
        let mut inner = self.inner.lock().unwrap();
        inner.hold_queue = false;
        inner.failover = None;
        if let Err(e) = result {
            self.flush_queue(&mut inner);
            return Err(e);
        }
        // Ход так и не закрылся (CLI не ответил на interrupt) — его сообщения всё равно повторяем.
        let unanswered: Vec<UserInput> = inner.last_turn_inputs.take().unwrap_or_default();
        let current: Vec<UserInput> = inner.turn.take().map(|t| t.inputs).unwrap_or_default();
        self.set_state(&mut inner, |s| s.turn = None);
        let queued = std::mem::take(&mut inner.queue);
        let inputs: Vec<&UserInput> = unanswered.iter().chain(current.iter()).chain(queued.iter().map(|q| &q.input)).collect();
        let count = inputs.len();
        if count == 0 {
            return Ok(0);
        }
        let merged = merge_inputs(inputs);
        let name = model.clone().unwrap_or_else(|| "по умолчанию".into());
        self.notice(&mut inner, NoticeLevel::Info, format!("Повтор на модели {name}: сообщений {count}"));
        self.deliver(&mut inner, &merged)?;
        for q in &queued {
            self.mark_delivered(&mut inner, &q.item_id);
        }
        let status = if inner.pending.is_empty() { SessionStatus::Running } else { SessionStatus::Waiting };
        self.set_status(&mut inner, status);
        Ok(count)
    }

    /// Перед перезапуском на другой модели (граница подписки Claude, `desk-server/src/failover.rs`):
    /// прервать ход, как «сменить модель и повторить», и забрать то, на что модель так и не ответила
    /// (сообщения хода и очередь) одним сообщением — панель отправит его в новый процесс. Очередь
    /// больше не отправляется: сессию сейчас закроют.
    pub async fn take_unanswered(&self) -> anyhow::Result<Option<UserInput>> {
        let busy = {
            let mut inner = self.inner.lock().unwrap();
            if Self::finished(&inner) {
                bail!("Сессия завершена");
            }
            inner.hold_queue = true;
            inner.turn.is_some()
        };
        self.log("failover", "перезапуск на другой модели: забираю неотвеченные сообщения");
        if busy {
            if let Err(e) = self.interrupt().await {
                self.log("failover", &format!("interrupt: {e:#}"));
            }
            self.wait_turn_closed().await;
        }
        let mut inner = self.inner.lock().unwrap();
        inner.failover = None;
        let unanswered: Vec<UserInput> = inner.last_turn_inputs.take().unwrap_or_default();
        let current: Vec<UserInput> = inner.turn.take().map(|t| t.inputs).unwrap_or_default();
        self.set_state(&mut inner, |s| s.turn = None);
        let queued = std::mem::take(&mut inner.queue);
        for q in &queued {
            self.mark_delivered(&mut inner, &q.item_id);
        }
        let inputs: Vec<&UserInput> = unanswered.iter().chain(current.iter()).chain(queued.iter().map(|q| &q.input)).collect();
        if inputs.is_empty() {
            return Ok(None);
        }
        // В новой сессии это сообщение видно в ленте: подпись — тексты владельца, как он их писал.
        let display: Vec<&str> = inputs.iter().map(|i| i.display_text.as_str()).filter(|t| !t.is_empty()).collect();
        let mut merged = merge_inputs(inputs.iter().copied());
        merged.display_text = display.join("\n\n");
        Ok(Some(merged))
    }

    /// Прерывание владельцем («Стоп» в панели): оборванный так ход сам не продолжается.
    pub async fn interrupt_by_owner(&self) -> anyhow::Result<()> {
        self.inner.lock().unwrap().owner_interrupted = true;
        self.interrupt().await
    }

    pub async fn interrupt(&self) -> anyhow::Result<()> {
        self.process.request(json!({ "subtype": "interrupt" })).await.map(|_| ())
    }

    /// Модель на ходу (`set_model`, как `Query.setModel` в Agent SDK). Новая модель действует со
    /// следующего хода; `None` — модель по умолчанию Claude Code.
    pub async fn set_model(&self, model: Option<String>) -> anyhow::Result<()> {
        // Алиас подписки (`opus`) в процессе, запущенном на модели не из подписки, CLI разрешил бы
        // слотом (`ANTHROPIC_DEFAULT_OPUS_MODEL=cursor/…`) — запросы ушли бы не той модели.
        if let Some(slot) = crate::model_env::main_remap(&self.launch_env_models, model.as_deref()) {
            self.log("model", &format!("set_model {model:?} отклонён: в этом процессе алиас уходит на {slot} — нужен перезапуск"));
            bail!("{NEEDS_RESTART}: в этом процессе {} ушла бы на {slot}", model.as_deref().unwrap_or("модель по умолчанию"));
        }
        // Как SDK: без модели поле не передаётся (сброс на модель по умолчанию).
        let request = match &model {
            Some(m) => json!({ "subtype": "set_model", "model": m }),
            None => json!({ "subtype": "set_model" }),
        };
        self.process.request(request).await?;
        let mut inner = self.inner.lock().unwrap();
        // Окружение запущенного процесса не меняется: слоты остаются от модели запуска.
        let before = inner.state.model.clone();
        if crate::model_env::crosses_subscription(before.as_deref(), model.as_deref()) {
            self.log(
                "model",
                &format!(
                    "смена {before:?} → {model:?} через границу подписки Claude; слоты окружения остаются от модели запуска {:?}",
                    self.spawn_model
                ),
            );
            if crate::model_env::crosses_subscription(self.spawn_model.as_deref(), model.as_deref()) {
                self.notice(&mut inner, NoticeLevel::Info, crate::model_env::SWITCH_NOTICE);
            }
        }
        inner.failover = None;
        // После `take_unanswered` (смена модели у куратора и агента доски без перезапуска) очередь
        // снова отправляется: сессия продолжает работать на новой модели.
        inner.hold_queue = false;
        self.set_state(&mut inner, |s| {
            s.model = model;
            s.reported_model = None;
            s.exhausted = None;
        });
        Ok(())
    }

    pub fn close(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.state.status == SessionStatus::Closed {
            return;
        }
        let pending: Vec<(String, PendingPermission)> = inner.pending.drain().collect();
        for (id, p) in pending {
            self.respond(&p.control_request_id, PermissionResult::deny("Сессия закрыта").with_tool_use_id(p.tool_use_id));
            self.mark_permission(&mut inner, &id, PermissionStatus::Cancelled);
        }
        self.process.close();
        self.shared.live_sdk.lock().unwrap().remove(&self.id);
        self.set_status(&mut inner, SessionStatus::Closed);
    }

    // ---------- вывод claude ----------

    pub(super) async fn pump(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<Incoming>) {
        while let Some(incoming) = rx.recv().await {
            match incoming {
                Incoming::Message(m) => self.handle(*m),
                Incoming::ControlRequest(r) => self.on_control_request(r),
                Incoming::Cancel(c) => self.on_cancel(&c.request_id),
                Incoming::Unparsed(_) => {}
                Incoming::Stderr(line) => self.on_stderr(&line),
                Incoming::Exited(info) => {
                    self.on_exit(info);
                    break;
                }
            }
        }
    }

    /// Строка stderr во время хода, похожая на ошибку, — в шапку зависшего хода.
    pub(super) fn on_stderr(&self, line: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.turn.is_none() {
            return;
        }
        if self.check_exhausted(&mut inner, line, None) || !stderr_error(line) {
            return;
        }
        let text = crate::session_log::clip(line, 500).to_string();
        self.set_state(&mut inner, |s| {
            if let Some(t) = &mut s.turn {
                t.error = Some(format!("stderr: {text}"));
            }
        });
    }

    pub(super) fn on_exit(&self, info: ExitInfo) {
        self.shared.live_sdk.lock().unwrap().remove(&self.id);
        let mut inner = self.inner.lock().unwrap();
        inner.turn = None;
        if !inner.queue.is_empty() {
            let n = inner.queue.len();
            self.log("queue", &format!("сессия завершилась, не доставлено из очереди: {n}"));
            if !Self::finished(&inner) {
                self.notice(&mut inner, NoticeLevel::Error, format!("Не доставлено сообщений из очереди: {n} — сессия завершилась. Продолжите разговор и отправьте их снова."));
            }
        }
        let pending: Vec<String> = inner.pending.drain().map(|(id, _)| id).collect();
        for id in pending {
            self.mark_permission(&mut inner, &id, PermissionStatus::Cancelled);
        }
        if Self::finished(&inner) {
            // Ход снят — событие будит тех, кто ждёт его конца (`wait_turn_closed`).
            self.set_state(&mut inner, |s| s.turn = None);
            return;
        }
        tracing::info!("сессия {}: claude вышел (код {:?}, сигнал {:?})", self.id, info.code, info.signal);
        match info.error() {
            Some(error) => {
                let tail: Vec<&str> = info.stderr.trim().lines().collect();
                let stderr = tail[tail.len().saturating_sub(5)..].join("\n");
                let text = if stderr.is_empty() {
                    format!("Claude Code завершился с ошибкой: {error}")
                } else {
                    format!("Claude Code завершился с ошибкой: {error}\n\n{stderr}")
                };
                self.notice(&mut inner, NoticeLevel::Error, text);
                self.set_state(&mut inner, |s| {
                    s.status = SessionStatus::Error;
                    s.error = Some(error);
                });
            }
            None => self.set_status(&mut inner, SessionStatus::Closed),
        }
        self.set_state(&mut inner, |s| s.turn = None);
    }
}

#[cfg(test)]
mod disallowed_tests {
    use super::disallowed_for;
    use crate::setup::ClaudeSetup;

    #[test]
    fn builtin_search_denied_only_for_non_claude_models() {
        let setup = ClaudeSetup {
            disallowed_tools: vec!["Bash(git push --force*)".into()],
            non_claude_disallowed_tools: vec!["WebSearch".into()],
            env: vec![],
            settings: None,
            ..Default::default()
        };
        for m in [None, Some("opus"), Some("claude-sonnet-4-5")] {
            assert_eq!(disallowed_for(&setup, m), vec!["Bash(git push --force*)"], "{m:?}");
        }
        for m in ["gpt-5", "gemini-2.5-pro", "bothub/claude-sonnet-4-5", "cursor/gpt-5"] {
            assert_eq!(disallowed_for(&setup, Some(m)), vec!["Bash(git push --force*)", "WebSearch"], "{m}");
        }
    }
}
