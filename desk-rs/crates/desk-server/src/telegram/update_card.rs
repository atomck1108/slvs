//! Карточка новой версии панели: сверка с `update::Updater`, кнопки «Обновить» / «Позже», `/update`.

use super::*;

/// Идёт обновление панели.
fn is_running(state: &str) -> bool {
    matches!(state, "pulling" | "building" | "restarting")
}

impl Telegram {
    /// Правка сообщения карточки новой версии; ошибка — в журнал и статус.
    async fn edit_card(&self, bot: &Bot, chat: i64, message_id: i64, text: &str, markup: Value) {
        if let Err(e) = retrying(|| bot.edit_text(chat, message_id, text, markup.clone(), true)).await {
            self.warn("правка карточки обновления", &e);
        }
    }

    /// Карточка новой версии ↔ [`crate::update::Updater::status`]: новая версия — карточка (одна на
    /// версию; `force` — `/update`: прислать заново), запуск из панели — «запущено», итог обновления —
    /// сообщение «обновлено до …» или ошибка с хвостом журнала.
    pub async fn reconcile_update(&self, desk: &Arc<Desk>, force: bool) {
        let _g = self.update_lock.lock().await;
        let Some((bot, chat)) = self.ready() else { return };
        let s = desk.updater.status().await;
        if !s.configured {
            return;
        }
        let settings = self.st.lock().unwrap().settings.clone();
        let secrets = self.known(desk);
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let card = self.st.lock().unwrap().update.clone();
        let running = is_running(s.state);
        if let Some(c) = &card {
            match c.state {
                UpdState::Applying if running => return,
                UpdState::Applying => {
                    if s.state == "failed" && (c.started.is_none() || s.run_started == c.started) {
                        let msg = render::update_failed(s.run_error.as_deref().unwrap_or("ошибка"), &s.log_tail, s.log_path.as_deref(), &known);
                        if let Err(e) = retrying(|| bot.send_message(chat, &msg, None, false, Some(c.message_id), true)).await {
                            return self.warn("итог обновления", &e);
                        }
                        let r = render::update_card(&s.check, s.blocked.as_deref(), true, &settings.panel_url, &known);
                        let text = render::with_line(&r.text, "❌ Прошлое обновление не удалось — подробности ниже.", &known);
                        let markup = Self::update_markup(&c.token, &r.rows);
                        self.edit_card(&bot, chat, c.message_id, &text, markup).await;
                        self.set_update(Some(UpdCard { text: r.text, state: UpdState::Failed, ..c.clone() }));
                        return;
                    }
                    let done = s.updated.as_ref().filter(|u| c.started.is_none_or(|st| u.at >= st));
                    if let Some(u) = done {
                        let msg = render::update_done(&u.from, &u.to, &known);
                        if let Err(e) = retrying(|| bot.send_message(chat, &msg, None, false, Some(c.message_id), true)).await {
                            return self.warn("итог обновления", &e);
                        }
                        let text = render::with_line(&c.text, &format!("✓ Обновлено до {}", render::short(&u.to)), &known);
                        let _ = retrying(|| bot.edit_text(chat, c.message_id, &text, no_buttons(), true)).await;
                        self.set_update(Some(UpdCard { state: UpdState::Closed, ..c.clone() }));
                        return;
                    }
                    if c.started.is_some_and(|st| crate::update::now_secs() - st > UPD_GIVE_UP_SECS) {
                        self.set_update(Some(UpdCard { state: UpdState::Closed, ..c.clone() }));
                    }
                    return;
                }
                UpdState::Offered | UpdState::Failed if running => {
                    let text = render::with_line(&c.text, "⏳ Обновление запущено (в панели)…", &known);
                    self.edit_card(&bot, chat, c.message_id, &text, no_buttons()).await;
                    self.set_update(Some(UpdCard { state: UpdState::Applying, started: s.run_started, ..c.clone() }));
                    return;
                }
                _ => {}
            }
        }
        if running || !s.check.available || s.check.error.is_some() {
            return;
        }
        let on = settings.kinds.get("update").copied().unwrap_or(true);
        let key = update_key(&s.check);
        if !force && (!on || card.as_ref().is_some_and(|c| c.key == key)) {
            return;
        }
        if let Some(c) = card.as_ref().filter(|c| matches!(c.state, UpdState::Offered | UpdState::Failed)) {
            let line = if c.key == key { "— Предложено заново ниже." } else { "— Есть версия новее — карточка ниже." };
            let text = render::with_line(&c.text, line, &known);
            let _ = retrying(|| bot.edit_text(chat, c.message_id, &text, no_buttons(), true)).await;
        }
        let r = render::update_card(&s.check, s.blocked.as_deref(), false, &settings.panel_url, &known);
        let token = random_token(12);
        let markup = Self::update_markup(&token, &r.rows);
        match retrying(|| bot.send_message(chat, &r.text, Some(markup.clone()), settings.quiet_now(), None, true)).await {
            Ok(mid) => {
                self.set_update(Some(UpdCard { key, message_id: mid, text: r.text, state: UpdState::Offered, token, started: None }));
                self.note_send("update", "", settings.quiet_now());
            }
            Err(e) => self.warn("карточка новой версии", &e),
        }
    }

    /// Нажатие на кнопку карточки новой версии (`upd:` / `later:` + токен карточки).
    pub(super) async fn on_update_tap(&self, desk: &Arc<Desk>, bot: &Bot, data: &str) -> Option<String> {
        let (update, token) = if let Some(t) = data.strip_prefix("upd:") { (true, t) } else { (false, data.strip_prefix("later:")?) };
        let _g = self.update_lock.lock().await;
        let card = self.st.lock().unwrap().update.clone();
        let Some(c) = card.filter(|c| c.token == token) else { return Some("Карточка уже закрыта".into()) };
        let chat = self.owner().1?;
        let secrets = self.known(desk);
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        if !update {
            if c.state == UpdState::Applying {
                return Some(crate::update::ALREADY.into());
            }
            let text = render::with_line(&c.text, "Отложено. Когда будете готовы — /update или плашка в панели.", &known);
            self.edit_card(bot, chat, c.message_id, &text, no_buttons()).await;
            self.set_update(Some(UpdCard { state: UpdState::Later, ..c }));
            return Some("Отложено".into());
        }
        if c.state == UpdState::Closed {
            return Some("Карточка уже закрыта".into());
        }
        let t0 = crate::update::now_secs();
        match crate::update::start(desk).await {
            Ok(crate::update::Started::Task { number, .. }) => {
                let line = format!("🔀 У вас свои правки: заведена задача обновления #{number} — слияние идёт в её worktree, спорные места придут вопросом. После слияния — «Установить» в панели.");
                let text = render::with_line(&c.text, &line, &known);
                self.edit_card(bot, chat, c.message_id, &text, no_buttons()).await;
                self.set_update(Some(UpdCard { state: UpdState::Closed, ..c }));
                Some(format!("Задача обновления #{number}"))
            }
            Ok(crate::update::Started::Build) => {
                let started = desk.updater.status().await.run_started;
                let text = render::with_line(&c.text, "⏳ Обновление запущено (из Telegram)… Итог придёт сюда.", &known);
                self.edit_card(bot, chat, c.message_id, &text, no_buttons()).await;
                self.set_update(Some(UpdCard { state: UpdState::Applying, started, ..c }));
                Some("Обновление запущено".into())
            }
            Err(e) if crate::update::is_already(&e) => Some(e),
            Err(e) => {
                let s = desk.updater.status().await;
                if s.state == "failed" && s.run_started.is_some_and(|r| r >= t0) {
                    // Не дошло до сборки (слияние с origin): ошибку с журналом пришлёт сверка.
                    self.set_update(Some(UpdCard { state: UpdState::Applying, started: s.run_started, ..c }));
                } else {
                    let msg = render::note(&format!("Обновить не получилось: {e}"), &known);
                    if let Err(e) = bot.send_message(chat, &msg, None, false, Some(c.message_id), true).await {
                        self.warn("ответ владельцу", &e);
                    }
                }
                Some(clip(&e, 180))
            }
        }
    }

    /// `/update`: проверить и прислать карточку; `None` — карточка отправлена.
    pub(super) async fn update_command(&self, desk: &Arc<Desk>) -> Option<String> {
        let s = desk.updater.status().await;
        if !s.configured {
            return Some("Обновление из программы недоступно для этой установки: поставьте S.L.V.S. скриптом install-linux.sh или из релиза (DMG, установщик Windows, пакет Arch).".into());
        }
        if is_running(s.state) {
            let stage = s.stage.map(|st| format!(": {} ({}/{})", st.label, st.index, st.total)).unwrap_or_default();
            return Some(format!("{}{stage}, {}%", crate::update::ALREADY, (s.progress * 100.0).round() as i64));
        }
        desk.updater.check().await;
        desk.bus.emit(DeskEvent::UpdateChanged { manual: false });
        let s = desk.updater.status().await;
        if let Some(e) = &s.check.error {
            return Some(format!("Проверка не удалась: {e}"));
        }
        if !s.check.available {
            let branch = if s.check.branch.is_empty() { String::new() } else { format!(" (ветка {})", s.check.branch) };
            return Some(format!("Установлена последняя версия: {}{branch}.", render::short(&s.check.current)));
        }
        self.reconcile_update(desk, true).await;
        None
    }
}
