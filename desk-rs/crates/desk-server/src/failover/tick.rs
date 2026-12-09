use super::*;

impl Failover {
    /// Вернуть на свою модель сессии, чей провайдер снова доступен, — между ходами.
    pub async fn tick(self: &Arc<Self>, env: Arc<dyn FailoverEnv>) {
        self.tick_returns(env.clone()).await;
        self.tick_parked(env).await;
    }

    async fn tick_returns(self: &Arc<Self>, env: Arc<dyn FailoverEnv>) {
        let records = self.state.lock().unwrap().switched.clone();
        if records.is_empty() {
            return;
        }
        let backend = env.backend();
        let active = backend.active_sessions(None, TaskFilter::Any);
        let now = Utc::now();
        // Сессии нет больше суток — запись больше не нужна.
        let stale: Vec<String> = records
            .iter()
            .filter(|w| !active.iter().any(|s| w.matches(s)) && parse(&w.at).is_none_or(|t| now - t > chrono::Duration::hours(24)))
            .map(|w| w.session_id.clone())
            .collect();
        if !stale.is_empty() {
            self.update(|st| st.switched.retain(|w| !stale.contains(&w.session_id)));
        }
        if !self.cfg.return_to_preferred || !self.cfg.enabled {
            return;
        }
        env.refresh().await;
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        for w in records {
            let Some(s) = active.iter().find(|s| w.matches(s)) else { continue };
            let av = self.availability(&models, stopped, self.paid_ok(&*env, Some(&w.project_id), w.role), &cooldowns);
            if s.status != SessionStatus::Idle || !self.may_return(s, &w) || av.unavailable(w.preferred.as_deref(), w.role).is_some() {
                continue;
            }
            // Отметка «исчерпан» снята по времени или остывание кончилось — это ещё не доступность:
            // сначала проверочный запрос к своей модели.
            if !env.probe(w.preferred.as_deref()).await {
                continue;
            }
            self.return_one(env.clone(), s, &w).await;
        }
    }

    async fn return_one(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, s: &SessionState, w: &Switched) {
        if !self.busy.lock().unwrap().insert(s.id.clone()) {
            return;
        }
        let backend = env.backend();
        let restart = needs_restart(s, s.model.as_deref(), w.preferred.as_deref());
        let what = match w.provider_label() {
            "" => format!("Модель {} снова доступна", name(w.preferred.as_deref())),
            label => format!("{label} снова доступен"),
        };
        let notice = format!("{what} → возвращено на {}", name(w.preferred.as_deref()));
        let id = if restart {
            match env.restart(s, w.role, w.preferred.clone(), false).await {
                Ok(id) => {
                    wait_idle(&backend, &id).await;
                    Some(id)
                }
                Err(e) => {
                    tracing::warn!("сессия {}: не вернуть на {:?}: {e:#}", s.id, w.preferred);
                    None
                }
            }
        } else {
            backend.set_model(&s.id, w.preferred.clone()).await.ok().map(|_| s.id.clone())
        };
        self.busy.lock().unwrap().remove(&s.id);
        let Some(id) = id else { return };
        let _ = backend.post_notice(&id, &notice).await;
        if let Some(fresh) = backend.session(&id) {
            env.mark(&fresh, &format!("модель вернулась: {} → {}", name(s.model.as_deref()), name(w.preferred.as_deref())));
        }
        tracing::info!("сессия {}: {notice}", s.id);
        // Ход сорвался и ждал модели — продолжить сразу на вернувшейся, а не ждать владельца.
        let parked = self.state.lock().unwrap().parked.iter().any(|p| p.matches(s));
        if parked {
            self.update(|st| st.parked.retain(|p| !p.matches(s)));
            let why = format!("модель вернулась: {} → {}", name(s.model.as_deref()), name(w.preferred.as_deref()));
            let m = env.handoff(&id, &why, self.continue_msg()).await;
            let _ = backend.send(&id, m).await;
        }
        env.model_changed(s, w.preferred.as_deref(), "return");
        let task_id = crate::board::session::task_of_key(s.task_key.as_deref()).map(String::from);
        self.update(|st| st.switched.retain(|x| !x.matches(s)));
        self.record(
            SwitchEvent {
                at: iso(Utc::now()),
                session_id: id,
                sdk_session_id: s.sdk_session_id.clone(),
                title: s.title.clone(),
                project_id: s.project_id.clone(),
                task_id: task_id.clone(),
                role: w.role,
                from: s.model.clone(),
                to: w.preferred.clone(),
                reason: notice.clone(),
                kind: "return".into(),
                restarted: restart,
                by: "return".into(),
            },
        );
        if let Some(task) = &task_id {
            env.task_switched(&s.project_id, task, None, None).await;
            env.curator_note(&s.project_id, task, &format!("агент вернулся на свою модель {}", name(w.preferred.as_deref()))).await;
        }
        env.emit(DeskEvent::ModelFailover { notice: None });
    }

    /// Перед сообщением владельца: сессия на запасной модели, а своя уже доступна и смена без
    /// перезапуска — вернуть сразу (граница хода).
    pub async fn before_send(self: &Arc<Self>, env: Arc<dyn FailoverEnv>, s: &SessionState) {
        // Сообщение владельца само продолжает работу: своё «продолжай» уже не нужно.
        self.unpark(s);
        if !self.cfg.return_to_preferred || s.status != SessionStatus::Idle {
            return;
        }
        let Some(w) = self.state.lock().unwrap().switched.iter().find(|w| w.matches(s)).cloned() else { return };
        if !self.may_return(s, &w) || needs_restart(s, s.model.as_deref(), w.preferred.as_deref()) {
            return; // перезапуск сменил бы id сессии посреди отправки — вернёт фоновая проверка
        }
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        let paid = self.paid_ok(&*env, Some(&w.project_id), w.role);
        let available = self.availability(&models, stopped, paid, &cooldowns).unavailable(w.preferred.as_deref(), w.role).is_none();
        if available && env.probe(w.preferred.as_deref()).await {
            self.return_one(env, s, &w).await;
        }
    }

    pub(super) fn continue_msg(&self) -> OutgoingMessage {
        OutgoingMessage { display_text: self.cfg.continue_text.clone(), with_context: false, prompt: self.cfg.continue_text.clone(), images: vec![], attachments: vec![] }
    }

    /// Запомнить: ход сессии сорвался, переключиться не на что — продолжить сам, когда освободится.
    pub(super) fn park(&self, s: &SessionState, t: &FailoverTrigger, model: Option<&str>, head: &str) {
        let p = Parked {
            session_id: s.id.clone(),
            sdk_session_id: s.sdk_session_id.clone(),
            project_id: s.project_id.clone(),
            role: role_of(s),
            title: s.title.clone(),
            model: model.map(String::from),
            reason: head.to_string(),
            trigger: t.clone(),
            at: iso(Utc::now()),
        };
        self.update(|st| {
            st.parked.retain(|x| !x.matches(s));
            st.parked.push(p);
        });
    }

    fn unpark(&self, s: &SessionState) {
        let had = self.state.lock().unwrap().parked.iter().any(|p| p.matches(s));
        if had {
            self.update(|st| st.parked.retain(|p| !p.matches(s)));
        }
    }

    /// Ход сессии закончился удачно: сорванная работа продолжилась (сама или сообщением) — ждать нечего.
    pub fn turn_ok(&self, session_id: &str) {
        let had = self.state.lock().unwrap().parked.iter().any(|p| p.session_id == session_id);
        if had {
            self.update(|st| st.parked.retain(|p| p.session_id != session_id));
        }
    }

    /// Когда кончится ближайшее остывание (ISO), если есть.
    pub(super) fn earliest_free(&self) -> Option<String> {
        let now = Utc::now();
        let st = self.state.lock().unwrap();
        st.cooldowns.values().filter_map(|c| parse(&c.until)).filter(|u| *u > now).min().map(iso)
    }

    /// Сессии, ждущие продолжения: своя модель освободилась (остывание кончилось, проверочный
    /// запрос прошёл) — «продолжай» на ней; иначе в цепочке появилась доступная — переключение с
    /// повтором. Лимит переключений за час соблюдается: упёрлись — ждём молча.
    async fn tick_parked(self: &Arc<Self>, env: Arc<dyn FailoverEnv>) {
        let parked = self.state.lock().unwrap().parked.clone();
        if parked.is_empty() || !self.cfg.enabled {
            return;
        }
        let backend = env.backend();
        let active = backend.active_sessions(None, TaskFilter::Any);
        let now = Utc::now();
        let gone: Vec<String> = parked
            .iter()
            .filter(|p| !active.iter().any(|s| p.matches(s)) && parse(&p.at).is_none_or(|t| now - t > chrono::Duration::hours(24)))
            .map(|p| p.session_id.clone())
            .collect();
        if !gone.is_empty() {
            self.update(|st| st.parked.retain(|p| !gone.contains(&p.session_id)));
        }
        env.refresh().await;
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        for p in parked {
            let Some(s) = active.iter().find(|s| p.matches(s)) else { continue };
            if s.status != SessionStatus::Idle || self.busy.lock().unwrap().contains(&s.id) {
                continue;
            }
            let role = role_of(s);
            let av = self.availability(&models, stopped, self.paid_ok(&*env, Some(&s.project_id), role), &cooldowns);
            let current = s.model.clone().or_else(|| env.default_model(&s.project_id, role));
            if av.unavailable(current.as_deref(), role).is_none() {
                if !env.probe(current.as_deref()).await {
                    continue;
                }
                self.resume_parked(&*env, s, &p, current.as_deref()).await;
                continue;
            }
            if self.switches_last_hour(s) >= self.cfg.max_per_hour.max(1) {
                continue; // лимит переключений: подождём, пока спадёт или модель освободится
            }
            let preferred = self.state.lock().unwrap().switched.iter().find(|w| w.matches(s)).map(|w| w.preferred.clone()).unwrap_or(current.clone());
            let (chain, _) = self.chain(Some(&s.project_id), role);
            let full = Self::candidates(&chain, preferred.as_deref(), &models, role);
            if pick(&full, current.as_deref(), current.as_deref(), role, &av).is_none() {
                continue;
            }
            tracing::info!("сессия {}: ждала модель ({}) — в цепочке появилась доступная, переключаю", s.id, p.reason);
            self.unpark(s);
            let mut t = p.trigger.clone();
            t.provider = route(current.as_deref()).to_string();
            self.switch(env.clone(), s, t, None).await;
        }
    }

    /// Своя модель снова отвечает: одно «продолжай» сорванной сессии.
    async fn resume_parked(&self, env: &dyn FailoverEnv, s: &SessionState, p: &Parked, model: Option<&str>) {
        self.unpark(s);
        if let Some(task) = crate::board::session::task_of_key(s.task_key.as_deref()) {
            env.task_paused(&s.project_id, task, None).await;
        }
        let backend = env.backend();
        let notice = format!("Модель {} снова доступна → продолжаю прерванную работу", name(model));
        let _ = backend.post_notice(&s.id, &notice).await;
        tracing::info!("сессия {}: {notice} (ждала: {})", s.id, p.reason);
        let m = match backend.take_unanswered(&s.id).await.ok().flatten() {
            Some(m) => m,
            None => self.continue_msg(),
        };
        let m = env.handoff(&s.id, &format!("модель снова доступна после срыва ({})", p.reason), m).await;
        if backend.send(&s.id, m).await.is_err() {
            tracing::warn!("сессия {}: «продолжай» не ушло", s.id);
        }
        env.emit(DeskEvent::ModelFailover { notice: None });
    }

    /// Владелец сам сменил модель сессии — запасной она больше не считается.
    pub fn forget(&self, id: &str) {
        let had = self.state.lock().unwrap().switched.iter().any(|w| w.session_id == id);
        if had {
            self.update(|st| st.switched.retain(|w| w.session_id != id));
        }
    }

    /// Фоновая проверка возврата раз в 30 с.
    pub fn spawn(self: &Arc<Self>, env: Arc<dyn FailoverEnv>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                me.tick(env.clone()).await;
            }
        })
    }
}
