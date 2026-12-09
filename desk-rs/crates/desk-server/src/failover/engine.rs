use super::*;

impl Failover {
    pub fn load(cfg: FailoverConfig, data_dir: &Path) -> Arc<Failover> {
        let path = data_dir.join(STATE_FILE);
        let chains_path = data_dir.join(CHAINS_FILE);
        Arc::new(Failover {
            cfg,
            state: Mutex::new(load_json(&path)),
            saved: Mutex::new(load_json(&chains_path)),
            path,
            chains_path,
            busy: Mutex::new(HashSet::new()),
            batch: Mutex::new(Vec::new()),
            batch_pending: AtomicBool::new(false),
            rolled: Mutex::new(HashSet::new()),
        })
    }

    pub fn snapshot(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub(super) fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut st = self.state.lock().unwrap();
        let r = f(&mut st);
        let n = st.events.len();
        if n > MAX_EVENTS {
            st.events.drain(..n - MAX_EVENTS);
        }
        save_json(&self.path, &*st);
        r
    }

    /// Модели, явно названные в цепочках (панели и конфига, общих и проектов, всех ролей), без
    /// групп `*/*` и `*`: отбор списка моделей (`models::curate_cursor`) их не выкидывает.
    pub fn named_models(&self) -> Vec<String> {
        let saved = self.saved.lock().unwrap();
        let mut out: Vec<String> = Vec::new();
        let all = [&saved.global, &self.cfg.chains].into_iter().chain(saved.projects.values()).chain(self.cfg.projects.values());
        for chains in all {
            for chain in [&chains.default, &chains.curator, &chains.task].into_iter().flatten() {
                for m in chain {
                    if m != "*" && !m.ends_with("/*") && !out.contains(m) {
                        out.push(m.clone());
                    }
                }
            }
        }
        out
    }

    /// Цепочка роли и откуда она: `saved` (задана в панели), `config`, `auto` (встроенная).
    pub fn chain(&self, project_id: Option<&str>, role: Role) -> (Vec<String>, &'static str) {
        let saved = self.saved.lock().unwrap();
        let project = |c: Option<&Chains>| c.and_then(|c| c.get(role)).cloned();
        if let Some(pid) = project_id {
            if let Some(c) = project(saved.projects.get(pid)) {
                return (c, "saved");
            }
            if let Some(c) = project(self.cfg.projects.get(pid)) {
                return (c, "config");
            }
        }
        if let Some(c) = saved.global.get(role) {
            return (c.clone(), "saved");
        }
        if let Some(c) = self.cfg.chains.get(role) {
            return (c.clone(), "config");
        }
        (DEFAULT_CHAIN.iter().map(|s| s.to_string()).collect(), "auto")
    }

    /// Задать цепочку роли из панели (`None` — сбросить на конфиг или встроенную).
    pub fn set_chain(&self, project_id: Option<&str>, role: Role, chain: Option<Vec<String>>) {
        let mut saved = self.saved.lock().unwrap();
        let chain = chain.map(|c| {
            let mut out: Vec<String> = Vec::new();
            for m in c.into_iter().map(|m| m.trim().to_string()).filter(|m| !m.is_empty()) {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
            out
        });
        match project_id {
            Some(pid) => {
                let entry = saved.projects.entry(pid.to_string()).or_default();
                entry.set(role, chain);
                if entry.is_empty() {
                    saved.projects.remove(pid);
                }
            }
            None => saved.global.set(role, chain),
        }
        save_json(&self.chains_path, &*saved);
    }

    pub(super) fn availability<'a>(&'a self, models: &'a [ModelEntry], claude_stopped: bool, allow_paid: bool, cooldowns: &'a BTreeMap<String, Cooldown>) -> Availability<'a> {
        Availability { models, claude_stopped, allow_paid, cooldowns, no_tools: &self.cfg.no_tools, now: Utc::now() }
    }

    /// Переключение по цепочке роли может брать модели с оплатой по факту: `router.allowPaid` или
    /// BotHub, поставленный в цепочку владельцем ([`paid_consent`]). Автоматический выбор (доска,
    /// маршрутизатор: [`Failover::usable`], [`Failover::unavailable_now`]) — только по `allowPaid`.
    pub(super) fn paid_ok(&self, env: &dyn FailoverEnv, project_id: Option<&str>, role: Role) -> bool {
        env.allow_paid() || {
            let (chain, source) = self.chain(project_id, role);
            paid_consent(&chain, source)
        }
    }

    /// Кандидаты переключения: своя (`preferred`) первой, затем раскрытая цепочка. Задаче доски — только
    /// модели не слабее своей ([`strong_enough`]): нет таких — задача ждёт, а не уходит на Haiku/Grok.
    pub(super) fn candidates(chain: &[String], preferred: Option<&str>, models: &[ModelEntry], role: Role) -> Vec<String> {
        let mut full: Vec<String> = preferred.map(String::from).into_iter().collect();
        full.extend(expand(chain, preferred, models));
        if role == Role::Task {
            full.retain(|m| Some(m.as_str()) == preferred || strong_enough(m, preferred));
        }
        full
    }

    /// Доступные сейчас модели цепочки роли (своя первой), только из списка CLIProxy.
    pub async fn usable(&self, env: &dyn FailoverEnv, project_id: &str, role: Role) -> Vec<String> {
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let preferred = env.default_model(project_id, role);
        let (chain, _) = self.chain(Some(project_id), role);
        let full = Self::candidates(&chain, preferred.as_deref(), &models, role);
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        let av = self.availability(&models, stopped, env.allow_paid(), &cooldowns);
        let mut out: Vec<String> = Vec::new();
        for m in full {
            if models.iter().any(|e| e.id == m) && av.unavailable(Some(&m), role).is_none() && !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    /// Почему модель сейчас недоступна (`None` — доступна).
    pub async fn unavailable_now(&self, env: &dyn FailoverEnv, model: Option<&str>, role: Role) -> Option<String> {
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let cooldowns = self.state.lock().unwrap().cooldowns.clone();
        self.availability(&models, stopped, env.allow_paid(), &cooldowns).unavailable(model, role)
    }

    /// Пометить модели на остывании недоступными (выбор модели, маршрутизатор).
    pub fn annotate(&self, models: &mut [ModelEntry]) {
        let st = self.state.lock().unwrap();
        let now = Utc::now();
        for m in models.iter_mut().filter(|m| m.available) {
            let key = format!("model:{}", m.id);
            let c = st.cooldowns.get(&key).or_else(|| st.cooldowns.get(route(Some(&m.id))));
            if let Some(c) = c.filter(|c| parse(&c.until).is_some_and(|u| u > now)) {
                m.available = false;
                m.exhausted = Some(format!("{} (до {})", c.reason, hhmm(&c.until)));
            }
        }
    }

    /// Запомнить, что провайдер или модель недоступны (до сброса).
    pub(super) fn cool(&self, t: &FailoverTrigger, model: Option<&str>) {
        let now = Utc::now();
        let (key, until) = match t.kind.as_str() {
            "model_unavailable" => match model {
                Some(m) => (format!("model:{m}"), now + chrono::Duration::hours(self.cfg.model_cooldown_hours)),
                None => return,
            },
            "server_errors" => (t.provider.clone(), now + chrono::Duration::minutes(self.cfg.server_cooldown_mins)),
            // Лимит одной модели — остывает только она (у BotHub и Cursor другие модели работают).
            "rate_limit" | MODEL_LIMIT => {
                let until = t.until.as_deref().and_then(parse).unwrap_or(now + chrono::Duration::minutes(self.cfg.rate_cooldown_mins));
                match model {
                    Some(m) if model_scoped(t) => (format!("model:{m}"), until),
                    _ => (t.provider.clone(), until),
                }
            }
            // Исчерпание отмечает `provider_health`, остановку — `claude_stop`.
            _ => return,
        };
        let reason = headline(t);
        self.update(|st| {
            st.cooldowns.retain(|_, c| parse(&c.until).is_some_and(|u| u > now));
            st.cooldowns.insert(key, Cooldown { until: iso(until), reason });
        });
    }

    pub(super) fn switches_last_hour(&self, s: &SessionState) -> usize {
        let since = Utc::now() - chrono::Duration::hours(1);
        let st = self.state.lock().unwrap();
        st.events
            .iter()
            .filter(|e| e.kind == "switch" && parse(&e.at).is_some_and(|t| t > since))
            .filter(|e| e.session_id == s.id || (e.sdk_session_id.is_some() && e.sdk_session_id == s.sdk_session_id))
            .count()
    }

    /// Возврат на свою модель у этой сессии за последний час.
    pub(super) fn returned_last_hour(&self, s: &SessionState) -> bool {
        let since = Utc::now() - chrono::Duration::hours(1);
        let st = self.state.lock().unwrap();
        st.events
            .iter()
            .filter(|e| e.kind == "return" && parse(&e.at).is_some_and(|t| t > since))
            .any(|e| e.session_id == s.id || (e.sdk_session_id.is_some() && e.sdk_session_id == s.sdk_session_id))
    }

    /// Можно ли вернуть сессию на свою модель: не закреплена владельцем, не «скакала», после
    /// переключения прошло `returnHoldMinutes`.
    pub(super) fn may_return(&self, s: &SessionState, w: &Switched) -> bool {
        if w.sticky || self.is_pinned(s) {
            return false;
        }
        let hold = chrono::Duration::minutes(self.cfg.return_hold_mins);
        !parse(&w.at).is_some_and(|t| Utc::now() - t < hold)
    }

    /// «Модель закреплена» у сессии (по id CLI разговора или панели).
    pub fn is_pinned(&self, s: &SessionState) -> bool {
        let st = self.state.lock().unwrap();
        st.pinned.contains(&s.id) || s.sdk_session_id.as_ref().is_some_and(|k| st.pinned.contains(k))
    }

    /// Закрепить модель сессии (автоматических возвратов нет) или снять закрепление.
    pub fn set_pinned(&self, s: &SessionState, on: bool) {
        let key = s.sdk_session_id.clone().unwrap_or_else(|| s.id.clone());
        self.update(|st| {
            st.pinned.remove(&s.id);
            if let Some(k) = &s.sdk_session_id {
                st.pinned.remove(k);
            }
            if on {
                st.pinned.insert(key);
            }
        });
    }

    /// Смена модели не автоматикой (владелец, перезапуск панели, маршрутизатор) — в список
    /// «Переключения» с тем, кто сменил.
    pub fn record_change(&self, s: &SessionState, from: Option<&str>, to: Option<&str>, by: &str, reason: &str) {
        if from == to {
            return;
        }
        self.record(SwitchEvent {
            at: iso(Utc::now()),
            session_id: s.id.clone(),
            sdk_session_id: s.sdk_session_id.clone(),
            title: s.title.clone(),
            project_id: s.project_id.clone(),
            task_id: crate::board::session::task_of_key(s.task_key.as_deref()).map(String::from),
            role: role_of(s),
            from: from.map(String::from),
            to: to.map(String::from),
            reason: reason.into(),
            kind: "manual".into(),
            restarted: false,
            by: by.into(),
        });
    }

    pub(super) fn record(&self, ev: SwitchEvent) {
        self.update(|st| st.events.push(ev));
    }
}

/// Ответ `GET /api/models/fallback`: цепочки по ролям и что из них сейчас доступно.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainView {
    pub role: Role,
    pub chain: Vec<String>,
    pub source: &'static str,
    /// Раскрытая цепочка с доступностью: `[{id, reason}]` (`reason` — почему не годится).
    pub expanded: Vec<Value>,
    /// Владелец поставил BotHub в цепочку сам: оплата по факту разрешена ей без `allowPaid`.
    pub paid_consent: bool,
    /// В цепочке есть BotHub (`bothub/*` или `bothub/<id>`).
    pub has_bothub: bool,
}

impl Failover {
    pub async fn view(&self, env: &dyn FailoverEnv, project_id: Option<&str>) -> Value {
        let models = env.models().await;
        let stopped = env.claude_stopped().await;
        let st = self.snapshot();
        let allow_paid = env.allow_paid();
        let chains: Vec<ChainView> = Role::ALL
            .into_iter()
            .map(|role| {
                let (chain, source) = self.chain(project_id, role);
                let consent = paid_consent(&chain, source);
                let av = self.availability(&models, stopped, allow_paid || consent, &st.cooldowns);
                let expanded = expand(&chain, None, &models)
                    .into_iter()
                    .map(|id| serde_json::json!({ "id": id, "reason": av.unavailable(Some(&id), role) }))
                    .collect();
                // BotHub во встроенной цепочке без `allowPaid` пропускается — это ловушка, о ней плашка.
                let has_bothub = chain.iter().any(|e| is_bothub_entry(e));
                ChainView { role, chain, source, expanded, paid_consent: consent, has_bothub }
            })
            .collect();
        let now = Utc::now();
        let cooldowns: BTreeMap<&String, &Cooldown> = st.cooldowns.iter().filter(|(_, c)| parse(&c.until).is_some_and(|u| u > now)).collect();
        serde_json::json!({
            "enabled": self.cfg.enabled,
            "returnToPreferred": self.cfg.return_to_preferred,
            "maxSwitchesPerHour": self.cfg.max_per_hour,
            "allowPaid": env.allow_paid(),
            "defaultChain": DEFAULT_CHAIN,
            "chains": chains,
            "switched": st.switched,
            "parked": st.parked,
            "events": st.events.iter().rev().take(100).collect::<Vec<_>>(),
            "cooldowns": cooldowns,
        })
    }
}

/// Тело `POST /api/models/fallback`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetChain {
    pub project: Option<String>,
    pub role: String,
    /// `null` — сбросить.
    pub chain: Option<Vec<String>>,
}

impl SetChain {
    pub fn role(&self) -> Option<Role> {
        Role::parse(&self.role)
    }
}
