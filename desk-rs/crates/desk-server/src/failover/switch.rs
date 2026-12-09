use super::*;

impl Failover {
    /// Повод от сессии: переключить её на следующую модель цепочки и повторить ход.
    pub async fn on_trigger(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, session_id: &str, t: FailoverTrigger) -> Outcome {
        let Some(s) = env.backend().session(session_id) else { return Outcome::Skipped };
        self.switch(env, &s, t, None).await
    }

    /// Переключить сессию. `pending` — сообщение, которое владелец как раз отправляет (остановка
    /// Claude): оно уйдёт уже на новой модели.
    pub async fn switch(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, s: &SessionState, t: FailoverTrigger, pending: Option<OutgoingMessage>) -> Outcome {
        if !self.cfg.enabled {
            return Outcome::Skipped;
        }
        if !self.busy.lock().unwrap().insert(s.id.clone()) {
            return Outcome::Skipped;
        }
        // Свежее состояние: повод мог прийти дважды (ошибка в ходе и остановка Claude), а первый уже
        // перезапустил сессию или сменил модель.
        let fresh = env.backend().session(&s.id).filter(|x| !matches!(x.status, SessionStatus::Closed | SessionStatus::Error));
        let out = match fresh {
            // Запрос слишком большой: сначала новый разговор на той же модели и повтор один раз; не
            // помогло (повод из уже начатой заново сессии) — обычная смена модели.
            Some(s) if t.kind == CONTEXT_TOO_LARGE && !self.rolled.lock().unwrap().contains(&s.id) => self.roll_fresh(env, &s, &t, pending).await,
            Some(s) if affects(&t, s.model.as_deref().or(env.default_model(&s.project_id, role_of(&s)).as_deref())) => self.switch_inner(env, &s, &t, pending).await,
            _ => Outcome::Skipped,
        };
        self.busy.lock().unwrap().remove(&s.id);
        out
    }

    async fn switch_inner(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, s: &SessionState, t: &FailoverTrigger, pending: Option<OutgoingMessage>) -> Outcome {
        let backend = env.backend();
        let role = role_of(s);
        let current = s.model.clone().or_else(|| env.default_model(&s.project_id, role));
        self.cool(t, current.as_deref());
        let head = headline(t);
        let task_id = crate::board::session::task_of_key(s.task_key.as_deref()).map(String::from);
        let event = |kind: &str, to: Option<String>, restarted: bool, id: &str| SwitchEvent {
            at: iso(Utc::now()),
            session_id: id.to_string(),
            sdk_session_id: s.sdk_session_id.clone(),
            title: s.title.clone(),
            project_id: s.project_id.clone(),
            task_id: task_id.clone(),
            role,
            from: current.clone(),
            to,
            reason: head.clone(),
            kind: kind.into(),
            restarted,
            by: "failover".into(),
        };
        if self.switches_last_hour(s) >= self.cfg.max_per_hour.max(1) {
            tracing::warn!("сессия {}: {head} — переключений за час уже {}, больше не переключаю", s.id, self.cfg.max_per_hour);
            let _ = backend
                .post_notice(&s.id, &format!("{head} — за час уже {} переключений модели, больше не переключаю сразу. Продолжу сам, когда модель освободится или лимит переключений спадёт.", self.cfg.max_per_hour))
                .await;
            self.park(s, t, current.as_deref(), &head);
            self.record(event("capped", None, false, &s.id));
            env.emit(DeskEvent::ModelFailover { notice: None });
            return Outcome::Capped;
        }
        let preferred = self.state.lock().unwrap().switched.iter().find(|w| w.matches(s)).map(|w| w.preferred.clone()).unwrap_or(current.clone());
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let (chain, source) = self.chain(Some(&s.project_id), role);
        let full = Self::candidates(&chain, preferred.as_deref(), &models, role);
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        let paid = env.allow_paid() || paid_consent(&chain, source);
        let av = self.availability(&models, stopped || (t.kind == "claude_stop"), paid, &cooldowns);
        let Some(next) = pick(&full, current.as_deref(), current.as_deref(), role, &av) else {
            tracing::warn!("сессия {}: {head} — в цепочке нет доступной модели", s.id);
            let when = self.earliest_free().map(|u| format!(" (≈ {})", hhmm(&u))).unwrap_or_default();
            let text = if role == Role::Task {
                format!("{head} — модели не слабее {} нет: задача на паузе, продолжу сам, когда такая освободится{when}.", name(preferred.as_deref()))
            } else {
                format!("{head} — переключиться не на что: все модели цепочки «{}» недоступны. Продолжу сам, когда какая-нибудь освободится{when}.", role.key())
            };
            let _ = backend.post_notice(&s.id, &text).await;
            if let Some(task) = &task_id {
                env.task_paused(&s.project_id, task, Some(&format!("{head}; нет модели не слабее {}", name(preferred.as_deref())))).await;
            }
            self.park(s, t, current.as_deref(), &head);
            self.record(event("none", None, false, &s.id));
            env.emit(DeskEvent::ModelFailover { notice: None });
            return Outcome::NoTarget;
        };
        let notice = format!("{head} → переключено на {next}");
        // Разговор не влезет в окно запасной модели — новый разговор с передачей дел (у обычного чата —
        // выжимка прежней ленты, у куратора и агента — план, записи и та же выжимка).
        let fresh = self.cfg.fresh_on_small_context
            && matches!((s.context_tokens, self.cfg.context_window(&next)), (Some(used), Some(w)) if used * 10 > w * 7);
        // Граница подписки — относительно модели, с которой запущен процесс (по ней слоты окружения),
        // а не той, что сессия показывает: `set_model` через границу оставил бы слоты прежними, а
        // алиас подписки слот разрешил бы в прежнюю модель.
        let restart = fresh || needs_restart(s, current.as_deref(), Some(&next));
        tracing::info!(
            "сессия {}: {notice}{}",
            s.id,
            if fresh { " (новый разговор с передачей дел: окно меньше разговора)" } else if restart { " (перезапуск CLI с --resume)" } else { "" }
        );
        let why = format!("модель сменилась: {} → {next} ({head}){}", name(current.as_deref()), if fresh { "; разговор начат заново — окно новой модели меньше прежнего разговора" } else { "" });
        if role.agentic() {
            env.checkpoint(s).await;
        }
        let continue_msg = || OutgoingMessage {
            display_text: self.cfg.continue_text.clone(),
            with_context: false,
            prompt: self.cfg.continue_text.clone(),
            images: vec![],
            attachments: vec![],
        };
        let (id, sent) = if restart {
            let taken = backend.take_unanswered(&s.id).await.ok().flatten();
            // Обычный чат в новом разговоре: выжимку прежнего собирает панель (куратору и агенту — `memory`).
            let mut digest = match (fresh, role) {
                (true, Role::Default) => chat_digest(&env, s, &format!("окно модели {next} меньше прежнего разговора")).await,
                _ => None,
            };
            let id = match env.restart(s, role, Some(next.clone()), fresh).await {
                Ok(id) => id,
                Err(e) => {
                    tracing::warn!("сессия {}: не перезапустить на {next}: {e:#}", s.id);
                    self.record(event("none", None, false, &s.id));
                    return Outcome::NoTarget;
                }
            };
            wait_idle(&backend, &id).await;
            let _ = backend.post_notice(&id, &notice).await;
            let mut sent = false;
            for m in [taken.or_else(|| pending.is_none().then(continue_msg)), pending].into_iter().flatten() {
                let mut m = if fresh { without_images(m) } else { m };
                if let Some(h) = digest.take() {
                    m.prompt = format!("{h}\n\n{}", m.prompt);
                }
                let m = env.handoff(&id, &why, m).await;
                sent |= backend.send(&id, m).await.is_ok();
            }
            (id, sent)
        } else if role.agentic() {
            // Куратор и агент: то же «сменить и повторить», но сообщение собирает панель — с передачей
            // дел и планом в начале (повтор внутри сессии отправил бы его без них).
            let _ = backend.post_notice(&s.id, &notice).await;
            let taken = backend.take_unanswered(&s.id).await.ok().flatten();
            let mut sent = false;
            if backend.set_model(&s.id, Some(next.clone())).await.is_ok() {
                for m in [taken.or_else(|| pending.is_none().then(continue_msg)), pending].into_iter().flatten() {
                    let m = env.handoff(&s.id, &why, m).await;
                    sent |= backend.send(&s.id, m).await.is_ok();
                }
            }
            (s.id.clone(), sent)
        } else {
            let _ = backend.post_notice(&s.id, &notice).await;
            let sent = match pending {
                Some(m) => backend.set_model(&s.id, Some(next.clone())).await.is_ok() && backend.send(&s.id, m).await.is_ok(),
                None => match backend.retry_with_model(&s.id, Some(next.clone())).await {
                    Ok(n) if n > 0 => true,
                    Ok(_) => backend.send(&s.id, continue_msg()).await.is_ok(),
                    Err(_) => backend.set_model(&s.id, Some(next.clone())).await.is_ok() && backend.send(&s.id, continue_msg()).await.is_ok(),
                },
            };
            (s.id.clone(), sent)
        };
        env.stop_touched(&s.id, s.sdk_session_id.as_deref()).await;
        let sdk = s.sdk_session_id.clone();
        // Переключение → возврат → снова переключение за час: модель скачет — остаёмся на запасной.
        let sticky = self.returned_last_hour(s);
        if sticky {
            let _ = backend
                .post_notice(&id, &format!("Модель скачет: за час уже было переключение и возврат. Остаюсь на {next} и сам не возвращаю — вернуть можно вручную."))
                .await;
            env.push(PushMessage {
                title: format!("Модель закреплена на запасной: {}", s.title),
                body: format!("{head} → {next}; сама больше не вернётся (скакала туда-обратно)"),
                url: "#/limits".into(),
                tag: format!("model-sticky-{}", s.sdk_session_id.as_deref().unwrap_or(&s.id)),
            })
            .await;
        }
        self.update(|st| {
            // Переключено и «продолжай» отправлено — ждать больше нечего.
            st.parked.retain(|p| !p.matches(s));
            st.switched.retain(|w| !w.matches(s));
            st.switched.push(Switched {
                session_id: id.clone(),
                sdk_session_id: sdk,
                project_id: s.project_id.clone(),
                task_key: s.task_key.clone(),
                role,
                title: s.title.clone(),
                preferred: preferred.clone(),
                current: Some(next.clone()),
                reason: head.clone(),
                kind: t.kind.clone(),
                at: iso(Utc::now()),
                sticky,
            });
        });
        env.model_changed(s, Some(&next), "failover");
        let ev = event("switch", Some(next.clone()), restart, &id);
        self.record(ev.clone());
        if let Some(task) = &task_id {
            env.task_paused(&s.project_id, task, None).await;
            env.task_switched(&s.project_id, task, Some(&next), Some(&head)).await;
            env.curator_note(&s.project_id, task, &format!("агент переключён на модель {next}: {head}")).await;
        }
        self.batch_notify(env.clone(), ev).await;
        env.emit(DeskEvent::ModelFailover { notice: None });
        Outcome::Switched { id, to: Some(next), restarted: restart, sent }
    }

    /// «Запрос слишком большой»: забрать неотвеченное, начать новый разговор на той же модели с
    /// передачей дел (прежний — «предыдущая часть») и отправить сообщение один раз, без картинок base64.
    async fn roll_fresh(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, s: &SessionState, t: &FailoverTrigger, pending: Option<OutgoingMessage>) -> Outcome {
        let backend = env.backend();
        let role = role_of(s);
        let current = s.model.clone().or_else(|| env.default_model(&s.project_id, role));
        let head = headline(t);
        if role.agentic() {
            env.checkpoint(s).await;
        }
        let taken = backend.take_unanswered(&s.id).await.ok().flatten();
        // Обычному чату передачу дел собирает панель из прежней ленты (у куратора и агента — `memory`:
        // план, записи и та же выжимка ходов).
        let mut handoff = match role {
            Role::Default => chat_digest(&env, s, &t_reason(&head)).await,
            _ => None,
        };
        let id = match env.restart(s, role, current.clone(), true).await {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!("сессия {}: {head} — новый разговор не начат: {e:#}", s.id);
                let _ = backend.post_notice(&s.id, &format!("{head} — новый разговор начать не удалось: {e:#}")).await;
                return Outcome::NoTarget;
            }
        };
        self.rolled.lock().unwrap().insert(id.clone());
        wait_idle(&backend, &id).await;
        let _ = backend
            .post_notice(&id, &format!("{head} → разговор начат заново с передачей дел (прежняя часть — в старых чатах); сообщение отправлено ещё раз"))
            .await;
        tracing::info!("сессия {}: {head} → новый разговор {id} на {}", s.id, name(current.as_deref()));
        let why = format!("{head}; разговор начат заново, прежняя часть — {}", s.sdk_session_id.as_deref().unwrap_or("?"));
        let continue_msg = OutgoingMessage {
            display_text: self.cfg.continue_text.clone(),
            with_context: false,
            prompt: self.cfg.continue_text.clone(),
            images: vec![],
            attachments: vec![],
        };
        let mut sent = false;
        for m in [taken.or_else(|| pending.is_none().then_some(continue_msg)), pending].into_iter().flatten() {
            let mut m = without_images(m);
            if let Some(h) = handoff.take() {
                m.prompt = format!("{h}\n\n{}", m.prompt);
            }
            let m = env.handoff(&id, &why, m).await;
            sent |= backend.send(&id, m).await.is_ok();
        }
        self.update(|st| {
            for w in st.switched.iter_mut().filter(|w| w.matches(s)) {
                w.session_id = id.clone();
                w.sdk_session_id = None;
            }
        });
        let task_id = crate::board::session::task_of_key(s.task_key.as_deref()).map(String::from);
        self.record(SwitchEvent {
            at: iso(Utc::now()),
            session_id: id.clone(),
            sdk_session_id: s.sdk_session_id.clone(),
            title: s.title.clone(),
            project_id: s.project_id.clone(),
            task_id,
            role,
            from: current.clone(),
            to: current.clone(),
            reason: head,
            kind: "fresh".into(),
            restarted: true,
            by: "failover".into(),
        });
        env.emit(DeskEvent::ModelFailover { notice: None });
        Outcome::Switched { id, to: current, restarted: true, sent }
    }

    /// Одно уведомление на пачку переключений (`notifyBatchSeconds`), а не на каждую сессию.
    async fn batch_notify(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, ev: SwitchEvent) {
        self.batch.lock().unwrap().push(ev);
        if self.cfg.batch_secs == 0 {
            self.flush_batch(&*env).await;
            return;
        }
        if self.batch_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let wait = Duration::from_secs(self.cfg.batch_secs);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            me.batch_pending.store(false, Ordering::SeqCst);
            me.flush_batch(&*env).await;
        });
    }

    async fn flush_batch(&self, env: &dyn FailoverEnv) {
        let batch = std::mem::take(&mut *self.batch.lock().unwrap());
        let Some(first) = batch.first() else { return };
        let (title, body) = if batch.len() == 1 {
            (format!("Модель переключена: {}", first.title), format!("{} → {}", first.reason, name(first.to.as_deref())))
        } else {
            let mut tos: Vec<String> = batch.iter().map(|e| name(e.to.as_deref())).collect();
            tos.dedup();
            (format!("Модели переключены: {} сессий", batch.len()), format!("{} → {}", first.reason, tos.join(", ")))
        };
        env.emit(DeskEvent::ModelFailover { notice: Some(crate::claude_stop::StopNotice { title: title.clone(), body: body.clone() }) });
        env.push(PushMessage { title, body, url: "#/limits".into(), tag: "model-failover".into() }).await;
    }
}

/// Ждать, пока поднятая сессия закончит то, что начала сама (до 60 с).
/// Смена модели сессии `s` на `to` — только перезапуском CLI: граница подписки относительно модели
/// запуска процесса (или текущей, если она неизвестна).
pub fn needs_restart(s: &SessionState, current: Option<&str>, to: Option<&str>) -> bool {
    let launch = s.launch_model.as_deref().or(current);
    desk_claude::model_env::needs_restart(launch, to) || crosses_subscription(current, to)
}

/// Передача дел обычного чата для нового разговора: что случилось и выжимка ходов прежнего (`s`).
async fn chat_digest(env: &Arc<dyn FailoverEnv>, s: &SessionState, why: &str) -> Option<String> {
    let sdk = s.sdk_session_id.as_deref()?;
    let items = env.backend().load_history(sdk, &s.cwd).await.unwrap_or_default();
    let items: Vec<desk_claude::ChatItem> = serde_json::to_value(&items).ok().and_then(|v| serde_json::from_value(v).ok())?;
    Some(desk_claude::oversize::handoff_text(Some(sdk), why, &items, env.handoff_tokens()))
}

/// «Запрос слишком большой для Cursor» → «запрос слишком большой для Cursor» (в середину фразы).
fn t_reason(head: &str) -> String {
    let mut c = head.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Сообщение без картинок base64: в новый разговор они не переносятся, файлы — путями из вложений.
pub fn without_images(mut m: OutgoingMessage) -> OutgoingMessage {
    if m.images.is_empty() {
        return m;
    }
    // Строки вложений (`[Вложение: путь]`) уже в тексте — картинка доступна модели файлом.
    let paths: Vec<String> = m.attachments.iter().filter(|a| a.image && !m.prompt.contains(&a.url)).map(|a| a.url.clone()).collect();
    if !paths.is_empty() && !m.prompt.contains("[Вложение") {
        m.prompt = format!("{}\n\nКартинки — файлами: {}", m.prompt, paths.join(", "));
    }
    m.images.clear();
    m
}

pub(super) async fn wait_idle(backend: &SharedBackend, id: &str) {
    for _ in 0..120 {
        match backend.session(id).map(|s| s.status) {
            Some(SessionStatus::Idle) | Some(SessionStatus::Closed | SessionStatus::Error) | None => return,
            _ => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

/// Повод «Claude остановлен на 95 %» для остановки и шлюза сообщений.
pub fn stop_trigger(stop_at: u32, until: Option<&str>) -> FailoverTrigger {
    FailoverTrigger {
        kind: "claude_stop".into(),
        provider: "claude".into(),
        label: "Claude".into(),
        reason: format!("лимит {stop_at} %"),
        detail: String::new(),
        until: until.map(String::from),
        at: iso(Utc::now()),
    }
}
