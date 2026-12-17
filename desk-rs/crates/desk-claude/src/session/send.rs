//! Отправка сообщений в CLI: ход, очередь панели, очистка контекста, самопродолжение оборванного хода.

use super::*;

impl DeskSession {

    // ---------- команды ----------

    /// Сообщение пользователя: текст, необязательный `<desk-context>` и вложения.
    pub fn send(&self, text: &str, context: Option<&str>, attachments: &[SavedAttachment]) -> anyhow::Result<()> {
        self.send_input(UserInput::build(text, context, attachments))
    }

    /// Сообщение, уже собранное панелью. Идёт ход — по умолчанию сразу в CLI (Claude Code вставит его
    /// в ход на следующем шаге, как в терминале); в очереди панели оно ждёт конца хода, только когда
    /// сразу нельзя (`must_queue`) — тогда его можно убрать или «отправить сейчас».
    pub fn send_input(&self, input: UserInput) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if Self::finished(&inner) {
            bail!("Сессия завершена");
        }
        inner.last_activity = Instant::now();
        let item_id = new_id();
        // Идёт очистка контекста — в очередь и без хода: уйдёт после `/clear`.
        let queued = (inner.turn.is_some() && self.must_queue(&inner)) || inner.clear_hold;
        let injected = inner.turn.is_some() && !queued;
        self.log(
            "send",
            &format!(
                "сообщение {item_id}: {} Б текста, картинок блоком {} ({}), вложений {} [{}] — {}",
                input.prompt.len(),
                input.images.len(),
                input.images.iter().map(|i| format!("{} {} Б base64", i.mime, i.data.len())).collect::<Vec<_>>().join(", "),
                input.attachments.len(),
                input.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
                if queued {
                    "в очередь (идёт ход)"
                } else if injected {
                    "отправлено посреди хода"
                } else {
                    "отправлено"
                }
            ),
        );
        if !queued {
            // Новое слово владельца: временный `default` после отказа проверки безопасности больше не нужен.
            self.restore_after_safety(&mut inner);
            self.deliver(&mut inner, &input)?;
        }
        // Служебное сообщение панели без текста для ленты (`/compact`) — без пузыря.
        if input.display_text.is_empty() {
            if queued {
                inner.queue.push(Queued { item_id, input });
            } else {
                let status = if inner.pending.is_empty() { SessionStatus::Running } else { SessionStatus::Waiting };
                self.set_status(&mut inner, status);
            }
            return Ok(());
        }
        self.upsert(
            &mut inner,
            ChatItem::User {
                id: item_id.clone(),
                ts: now_iso(),
                text: input.display_text.clone(),
                with_context: input.with_context,
                attachments: (!input.attachments.is_empty()).then(|| input.attachments.clone()),
                queued: queued.then_some(true),
            },
        );
        if queued {
            inner.queue.push(Queued { item_id, input });
            return Ok(());
        }
        let status = if inner.pending.is_empty() { SessionStatus::Running } else { SessionStatus::Waiting };
        self.set_status(&mut inner, status);
        Ok(())
    }

    /// Сообщение во время хода ждёт его конца: так задано (`chat.sendDuringTurn = queue`), идёт
    /// «сменить модель и повторить», провайдер исчерпан, ход завис или прерван защитой от петли —
    /// вставленное в такой ход сообщение потерялось бы вместе с ним.
    pub(super) fn must_queue(&self, inner: &Inner) -> bool {
        self.shared.queue_during_turn.load(std::sync::atomic::Ordering::Relaxed)
            || inner.hold_queue
            || inner.clear_hold
            || inner.state.exhausted.is_some()
            || inner.state.loop_alert.is_some()
            || inner.loop_interrupted
            || inner.exhausted_interrupted
            || inner.state.status == SessionStatus::Starting
            // CLI повторяет упавший запрос (полоса зависания): вставленное повиснет вместе с ходом,
            // а «сменить модель и повторить» отправит его из очереди заново.
            || inner.state.turn.as_ref().is_some_and(|t| t.retry.is_some() || t.error.is_some())
    }

    /// Пишет сообщение в CLI и начинает ход (или добавляет к идущему).
    pub(super) fn deliver(&self, inner: &mut Inner, input: &UserInput) -> anyhow::Result<()> {
        // `/clear` — команда CLI: передача дел перед ней сломала бы её (панель положит дела в следующее сообщение).
        if input.prompt.trim() == "/clear" {
            inner.clearing = true;
            inner.handoff = None;
        }
        match inner.handoff.take() {
            Some(h) => {
                let mut with = input.clone();
                with.prompt = format!("{h}\n\n{}", input.prompt);
                self.log("send", &format!("передача дел в начале сообщения: {} Б", h.len()));
                self.process.write(&user_message(with.content())).context("Сессия закрыта")?;
            }
            None => self.process.write(&user_message(input.content())).context("Сессия закрыта")?,
        }
        match inner.turn.as_mut() {
            Some(t) => {
                t.inputs.push(input.clone());
                t.injected.push(input.clone());
                t.images += input.images.len();
                // Владелец сказал новое: повторы до его слов петлёй не считаются.
                inner.loop_guard = Default::default();
            }
            None => {
                inner.late_inputs.clear();
                inner.turn = Some(TurnTrack {
                    started: Instant::now(),
                    first_event: None,
                    first_token: None,
                    inputs: vec![input.clone()],
                    injected: Vec::new(),
                    images: input.images.len(),
                });
                inner.exhausted_interrupted = false;
                inner.owner_interrupted = false;
                if !inner.hold_queue {
                    inner.failover = None;
                }
                inner.loop_guard = Default::default();
                inner.loop_blocked = false;
                inner.loop_interrupted = false;
                if inner.state.loop_alert.is_some() {
                    self.set_state(inner, |s| s.loop_alert = None);
                }
                self.log("turn", "ход начат");
                self.log(
                    "model",
                    &format!(
                        "выбрана {:?}; --model {:?}; переменные модели: {}; init {:?}; ответ {:?}",
                        inner.state.model,
                        self.spawn_model,
                        crate::model_env::model_vars(&self.launch_env_models),
                        inner.init_model,
                        inner.answer_model
                    ),
                );
            }
        }
        let messages = inner.turn.as_ref().map_or(0, |t| t.inputs.len());
        let compacting = is_compact(&input.prompt);
        self.set_state(inner, |s| match &mut s.turn {
            Some(t) => {
                t.messages = messages;
                t.compacting |= compacting;
            }
            None => {
                s.turn = Some(TurnInfo {
                    started_at: now_iso(),
                    first_event_at: None,
                    first_token_at: None,
                    retry: None,
                    error: None,
                    messages,
                    compacting,
                })
            }
        });
        Ok(())
    }

    pub(super) fn mark_delivered(&self, inner: &mut Inner, item_id: &str) {
        if let Some(mut item) = inner.transcript.find(item_id).cloned() {
            if let ChatItem::User { queued, .. } = &mut item {
                *queued = None;
            }
            self.upsert(inner, item);
        }
    }

    /// Начало очистки контекста: сообщения владельца с этого момента ждут в очереди (видны сразу).
    pub fn begin_clear(&self) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if Self::finished(&inner) {
            bail!("Сессия завершена");
        }
        inner.clear_hold = true;
        self.log("clear", "очистка контекста: сообщения ждут в очереди");
        Ok(())
    }

    /// `/clear` в CLI служебным ходом: без пузыря и итога в ленте. Только между ходами.
    pub fn clear_context(&self) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if Self::finished(&inner) {
            bail!("Сессия завершена");
        }
        if inner.turn.is_some() {
            bail!("Идёт ход — очистить контекст нельзя");
        }
        let input = UserInput { display_text: "/clear".into(), with_context: false, prompt: "/clear".into(), images: vec![], attachments: vec![] };
        self.deliver(&mut inner, &input)?;
        inner.quiet_turn = true;
        self.set_status(&mut inner, SessionStatus::Running);
        Ok(())
    }

    /// Конец очистки: передача дел — в начало следующего сообщения, очередь уходит в CLI.
    pub fn end_clear(&self, handoff: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        inner.clear_hold = false;
        if handoff.is_some() {
            inner.handoff = handoff;
        }
        self.log("clear", &format!("очистка контекста закончена, в очереди {}", inner.queue.len()));
        if inner.turn.is_none() {
            self.flush_queue(&mut inner);
        }
    }

    /// Очередь — одним сообщением в CLI (ход закончился).
    pub(super) fn flush_queue(&self, inner: &mut Inner) {
        if inner.queue.is_empty() || inner.hold_queue || inner.clear_hold || Self::finished(inner) {
            return;
        }
        let queued = std::mem::take(&mut inner.queue);
        let merged = merge_inputs(queued.iter().map(|q| &q.input));
        self.log("queue", &format!("ход закончился: отправляю очередь — {} сообщ., {} Б", queued.len(), merged.prompt.len()));
        if let Err(e) = self.deliver(inner, &merged) {
            self.log("queue", &format!("не отправлено: {e:#}"));
            self.notice(inner, NoticeLevel::Error, format!("Сообщения из очереди не отправлены: {e:#}"));
            inner.queue = queued;
            return;
        }
        for q in &queued {
            self.mark_delivered(inner, &q.item_id);
        }
        let status = if inner.pending.is_empty() { SessionStatus::Running } else { SessionStatus::Waiting };
        self.set_status(inner, status);
    }

    /// Снять сообщение из очереди.
    pub fn queue_remove(&self, item_id: &str) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let Some(pos) = inner.queue.iter().position(|q| q.item_id == item_id) else { bail!("Сообщение уже отправлено") };
        inner.queue.remove(pos);
        inner.transcript.remove(item_id);
        self.log("queue", &format!("сообщение {item_id} снято из очереди"));
        self.emit(SessionEvent::Removed { id: item_id.to_string() });
        Ok(())
    }

    /// Сообщение из очереди — в CLI сразу, посреди хода: Claude Code вставит его между шагами.
    pub fn queue_send_now(&self, item_id: &str) -> anyhow::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if Self::finished(&inner) {
            bail!("Сессия завершена");
        }
        if inner.clear_hold {
            bail!("Идёт очистка контекста — сообщение уйдёт само сразу после неё");
        }
        let Some(pos) = inner.queue.iter().position(|q| q.item_id == item_id) else { bail!("Сообщение уже отправлено") };
        let q = inner.queue.remove(pos);
        if let Err(e) = self.deliver(&mut inner, &q.input) {
            inner.queue.insert(pos, q);
            return Err(e);
        }
        self.log("queue", &format!("сообщение {item_id} отправлено посреди хода"));
        self.mark_delivered(&mut inner, item_id);
        Ok(())
    }

    /// Сообщения владельца, ждущие конца хода (очередь панели), одним — без снятия из очереди
    /// (снимок для продолжения после перезапуска).
    pub fn queued_input(&self) -> Option<UserInput> {
        let inner = self.inner.lock().unwrap();
        if inner.queue.is_empty() {
            return None;
        }
        let display: Vec<&str> = inner.queue.iter().map(|q| q.input.display_text.as_str()).filter(|t| !t.is_empty()).collect();
        let mut merged = merge_inputs(inner.queue.iter().map(|q| &q.input));
        merged.display_text = display.join("\n\n");
        Some(merged)
    }

    /// Ход оборвался не по воле владельца (`[ede_diagnostic]`, сбой связи с прокси) — продолжить
    /// самим один раз, без кнопки «Продолжить». Не продолжаем: владелец нажал «Стоп», идёт смена
    /// модели или повтор, провайдер исчерпан, петля, ждёт разрешения, ушла очередь, уже продолжали.
    pub(super) fn auto_continue(&self, inner: &mut Inner, broken: bool) {
        if !broken
            || inner.owner_interrupted
            || inner.auto_continued >= 1
            || inner.hold_queue
            || inner.failover.is_some()
            || inner.state.exhausted.is_some()
            || inner.state.loop_alert.is_some()
            || inner.turn.is_some()
            || !inner.pending.is_empty()
            || Self::finished(inner)
        {
            return;
        }
        inner.auto_continued += 1;
        let input = UserInput { display_text: "↻ Продолжаю сам: прошлый ход оборвался".into(), with_context: false, prompt: format!("[S.L.V.S.] {}", crate::turn_error::CONTINUE_PROMPT), images: vec![], attachments: vec![] };
        self.log("turn", "ход оборвался — продолжаю сам (один раз)");
        if let Err(e) = self.deliver(inner, &input) {
            self.log("turn", &format!("продолжение не ушло: {e:#}"));
            return;
        }
        self.upsert(inner, ChatItem::User { id: new_id(), ts: now_iso(), text: input.display_text.clone(), with_context: false, attachments: None, queued: None });
        self.set_status(inner, SessionStatus::Running);
    }
}

/// `/compact` в CLI (от панели или набранный владельцем).
fn is_compact(prompt: &str) -> bool {
    let p = prompt.trim_start();
    p == "/compact" || p.starts_with("/compact ")
}
