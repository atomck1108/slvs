//! Входящее: нажатия кнопок и сообщения владельца, привязка по коду, ответы на вопросы агентов.

use super::*;

impl Telegram {
    // ---------- входящие ----------

    pub(super) fn owner(&self) -> (Option<i64>, Option<i64>) {
        let st = self.st.lock().unwrap();
        (st.user_id, st.chat_id)
    }

    /// Одно обновление `getUpdates`.
    pub async fn handle_update(&self, desk: &Arc<Desk>, bot: &Bot, u: &Value) {
        if let Some(cb) = u.get("callback_query") {
            let (user, chat) = self.owner();
            let from = cb["from"]["id"].as_i64();
            let in_chat = cb["message"]["chat"]["id"].as_i64();
            if user.is_none() || from != user || in_chat != chat {
                return self.ignore();
            }
            let data = cb["data"].as_str().unwrap_or("");
            let text = match self.on_update_tap(desk, bot, data).await {
                Some(t) => t,
                None => self.on_callback(desk, bot, cb).await,
            };
            if let Err(e) = bot.answer_callback(cb["id"].as_str().unwrap_or(""), &text).await {
                self.warn("ответ на нажатие", &e);
            }
            self.reconcile(desk).await;
            self.reconcile_update(desk, false).await;
        } else if let Some(m) = u.get("message") {
            self.on_message(desk, bot, m).await;
        }
    }

    async fn on_callback(&self, desk: &Arc<Desk>, bot: &Bot, cb: &Value) -> String {
        let data = cb["data"].as_str().unwrap_or("");
        let Some((card, act)) = self.tokens.lock().unwrap().get(data).cloned() else {
            return "Карточка уже закрыта".into();
        };
        let danger_mode = self.st.lock().unwrap().settings.danger;
        match act {
            Act::Confirm(id) => {
                self.confirming.lock().unwrap().insert(id);
                "Подтвердите: «Да, точно разрешить»".into()
            }
            Act::Cancel(id) => {
                self.confirming.lock().unwrap().remove(&id);
                "Отменено".into()
            }
            Act::Decide(id, d) => {
                let danger = desk.approvals.get(&id).is_some_and(|a| a.kind == ApprovalKind::Tool && a.danger);
                if danger && d != "deny" {
                    if danger_mode == DangerMode::Off {
                        return "Опасное разрешают только в панели".into();
                    }
                    // Второе нажатие обязательно: без «Разрешить…» перед ним — сначала спросить.
                    if !self.confirming.lock().unwrap().remove(&id) {
                        self.confirming.lock().unwrap().insert(id);
                        return "Подтвердите: «Да, точно разрешить»".into();
                    }
                }
                let Ok(decision) = serde_json::from_value::<Decision>(json!(d)) else { return "Неизвестное действие".into() };
                let resp = crate::approvals::decide_as(desk, &id, decision, "telegram".into()).await;
                let ok = resp.status().is_success();
                let v: Value = axum::body::to_bytes(resp.into_body(), 1 << 16).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
                if !ok {
                    return clip(v["error"].as_str().unwrap_or("Не получилось"), 180);
                }
                let line = render::resolved_line(desk.approvals.get(&id).as_ref());
                if v["already"].as_bool() == Some(true) {
                    format!("Уже решено: {line}")
                } else {
                    line
                }
            }
            Act::Pick(id, qi, oi) => {
                let Some(a) = desk.approvals.get(&id) else { return "Карточка уже закрыта".into() };
                let qs = render::questions(&a.input);
                let Some((q, (label, _))) = qs.get(qi).and_then(|q| q.options.get(oi).map(|o| (q, o))) else { return "Вариант не найден".into() };
                {
                    let mut picks = self.picks.lock().unwrap();
                    let chosen = picks.entry(id.clone()).or_default().entry(qi).or_default();
                    if !q.multi {
                        *chosen = vec![label.clone()];
                    } else if let Some(i) = chosen.iter().position(|l| l == label) {
                        chosen.remove(i);
                    } else {
                        chosen.retain(|l| q.options.iter().any(|(o, _)| o == l));
                        chosen.push(label.clone());
                    }
                }
                self.after_pick(desk, &id, &qs).await.unwrap_or_else(|| format!("Выбрано: {}", clip(label, 100)))
            }
            Act::Submit(id) => {
                let Some(a) = desk.approvals.get(&id) else { return "Карточка уже закрыта".into() };
                let qs = render::questions(&a.input);
                let picks = self.picks.lock().unwrap().get(&id).cloned().unwrap_or_default();
                match render::answers_of(&qs, &picks) {
                    Some(answers) => self.send_answers(desk, &id, answers).await,
                    None => "Сначала выберите ответ на каждый вопрос".into(),
                }
            }
            Act::Custom(id, qi) => {
                let Some(a) = desk.approvals.get(&id) else { return "Карточка уже закрыта".into() };
                let Some(q) = render::questions(&a.input).into_iter().nth(qi) else { return "Вопроса уже нет".into() };
                let secrets = self.known(desk);
                let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
                let text = render::mask(&format!("Свой ответ на «{}»: напишите его ответом (reply) на это сообщение.", clip(&q.question, 200)), &known);
                self.ask_reply(bot, &card, &text, Prompt::Ask(id, qi)).await
            }
            Act::Answer(qid, d) => match crate::board::decisions::answer(desk, &qid, "", Some(&d), "telegram").await {
                Ok(v) if v["already"].as_bool() == Some(true) => "Уже отвечено".into(),
                Ok(_) => if d == "allow" { "Разрешено" } else { "Отклонено" }.into(),
                Err(e) => clip(&format!("{e:#}"), 180),
            },
            // Кнопки карточки новой версии идут своим токеном (`on_update_tap`).
            Act::Update | Act::Later => "Карточка уже закрыта".into(),
            Act::Reply(qid) => {
                let Some(q) = desk.board.decisions.get(&qid) else { return "Вопроса уже нет".into() };
                let text = format!("Ответ на «{}»: напишите его ответом (reply) на это сообщение.", clip(&q.title, 100));
                self.ask_reply(bot, &card, &text, Prompt::Decision(qid)).await
            }
        }
    }

    /// Просьба «напишите ответ» реплаем на карточку: сообщение с `force_reply`, ожидание — в `prompts`.
    async fn ask_reply(&self, bot: &Bot, card: &str, text: &str, prompt: Prompt) -> String {
        let Some(chat) = self.owner().1 else { return String::new() };
        let reply_to = self.st.lock().unwrap().sent.iter().find(|s| s.id == card).map(|s| s.message_id);
        let markup = json!({ "force_reply": true, "input_field_placeholder": "Ответ" });
        match bot.send_message(chat, text, Some(markup), false, reply_to, false).await {
            Ok(mid) => {
                self.prompts.lock().unwrap().insert(mid, prompt);
                "Напишите ответ".into()
            }
            Err(e) => {
                self.warn("просьба об ответе", &e);
                "Не получилось".into()
            }
        }
    }

    async fn on_message(&self, desk: &Arc<Desk>, bot: &Bot, m: &Value) {
        let text = m["text"].as_str().unwrap_or("").trim();
        let from = m["from"]["id"].as_i64();
        let chat = m["chat"]["id"].as_i64();
        let (user, owner_chat) = self.owner();
        if let Some(rest) = text.strip_prefix("/start") {
            let code = rest.trim();
            let wanted = self.pairing.lock().unwrap().clone();
            let fresh = wanted.as_ref().is_some_and(|(c, exp)| !code.is_empty() && c == code && now_millis() < *exp);
            if fresh && m["chat"]["type"].as_str() == Some("private") {
                if let (Some(f), Some(c)) = (from, chat) {
                    self.pair(f, c, &m["from"]);
                    let reply = "S.L.V.S. привязана: сюда будут приходить карточки «Ждут решения» и сообщения кураторов. Отвечайте кнопками или ответом (reply) на сообщение — реплай на сообщение куратора уходит ему в чат.";
                    if let Err(e) = bot.send_message(c, reply, None, false, None, false).await {
                        self.warn("сообщение о привязке", &e);
                    }
                    self.reconcile(desk).await;
                    return;
                }
            }
        }
        if user.is_none() || from != user || chat != owner_chat {
            return self.ignore();
        }
        let Some(c) = chat else { return };
        if text == "/update" || text.starts_with("/update@") {
            if let Some(answer) = self.update_command(desk).await {
                let secrets = self.known(desk);
                let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
                if let Err(e) = bot.send_message(c, &render::note(&answer, &known), None, true, m["message_id"].as_i64(), true).await {
                    self.warn("ответ владельцу", &e);
                }
            }
            return;
        }
        let reply_to = m["reply_to_message"]["message_id"].as_i64();
        // Реплай на сообщение куратора (или просто сообщение — куратору, который писал последним).
        if let Some(pid) = self.curator_route(reply_to, text, m) {
            return self.to_curator(desk, bot, c, m, &pid).await;
        }
        let answer = match reply_to {
            Some(r) if !text.is_empty() => self.free_text(desk, r, text).await,
            _ if text.starts_with("/start") => "Уже привязано.".to_string(),
            _ => "Отвечайте на карточки кнопками или ответом (reply) на нужное сообщение; куратору — реплаем на его сообщение. /update — проверить новую версию панели.".to_string(),
        };
        if let Err(e) = bot.send_message(c, &answer, None, true, m["message_id"].as_i64(), false).await {
            self.warn("ответ владельцу", &e);
        }
        self.reconcile(desk).await;
    }

    /// Выбор записан: если ответили на все вопросы и выбирать несколько нечего — отправить агенту.
    async fn after_pick(&self, desk: &Arc<Desk>, id: &str, qs: &[render::AskQ]) -> Option<String> {
        if qs.iter().any(|q| q.multi) {
            return None;
        }
        let picks = self.picks.lock().unwrap().get(id).cloned().unwrap_or_default();
        let answers = render::answers_of(qs, &picks)?;
        Some(self.send_answers(desk, id, answers).await)
    }

    /// Ответы на вопрос агента — в сессию через реестр (первый ответ решает, как у панели).
    async fn send_answers(&self, desk: &Arc<Desk>, id: &str, answers: BTreeMap<String, String>) -> String {
        match crate::approvals::answer_questions(desk, id, answers, "telegram").await {
            Ok(r) => {
                self.picks.lock().unwrap().remove(id);
                let line = render::resolved_line(desk.approvals.get(id).as_ref());
                if r.already {
                    format!("Уже решено: {line}")
                } else {
                    "Ответ передан агенту".into()
                }
            }
            Err(_) => "Вопрос уже закрыт".into(),
        }
    }

    /// Свой ответ на вопрос агента: записать; все отвечены и нет выбора нескольких — отправить.
    async fn own_answer(&self, desk: &Arc<Desk>, id: &str, qi: usize, text: &str) -> String {
        let Some(a) = desk.approvals.get(id).filter(|a| a.state == crate::approvals::ApprovalState::Pending) else { return "На этот вопрос уже ответили.".into() };
        let qs = render::questions(&a.input);
        if qi >= qs.len() {
            return "Вопроса уже нет.".into();
        }
        self.picks.lock().unwrap().entry(id.to_string()).or_default().insert(qi, vec![text.to_string()]);
        match self.after_pick(desk, id, &qs).await {
            Some(r) => r,
            None if qs.iter().any(|q| q.multi) => "Записано. Когда всё выбрано — «Отправить ответы».".into(),
            None => "Записано. Ответьте на остальные вопросы.".into(),
        }
    }

    /// Текст ответом на сообщение: в вопрос «Нужны решения» или агента, к которому он относится.
    async fn free_text(&self, desk: &Arc<Desk>, reply_to: i64, text: &str) -> String {
        let prompt = self.prompts.lock().unwrap().remove(&reply_to);
        let qid = match prompt {
            Some(Prompt::Decision(q)) => q,
            Some(Prompt::Ask(id, qi)) => return self.own_answer(desk, &id, qi, text).await,
            None => {
                let card = self.st.lock().unwrap().sent.iter().find(|s| s.message_id == reply_to).map(|s| s.id.clone());
                let Some(card) = card else { return "Это сообщение уже не ждёт ответа.".into() };
                // Ответ на карточку вопроса агента с одним вопросом — свой ответ на него.
                if let Some(a) = desk.approvals.get(&card).filter(|a| a.kind == ApprovalKind::Question) {
                    return match render::questions(&a.input).len() {
                        1 => self.own_answer(desk, &card, 0, text).await,
                        0 => "На этот вопрос отвечают в панели.".into(),
                        _ => "Вопросов несколько: нажмите «Свой ответ» у нужного.".into(),
                    };
                }
                let open: Vec<_> = desk
                    .board
                    .decisions
                    .of_digest(&card)
                    .into_iter()
                    .filter(|q| q.answered.is_none() && matches!(q.target, crate::board::decisions::Target::Plan { .. } | crate::board::decisions::Target::Task { .. }))
                    .collect();
                match open.as_slice() {
                    [q] => q.id.clone(),
                    [] => return "На эту карточку отвечают кнопками или в панели.".into(),
                    _ => return "Вопросов несколько: нажмите «Ответить текстом» у нужного.".into(),
                }
            }
        };
        match crate::board::decisions::answer(desk, &qid, text, None, "telegram").await {
            Ok(v) if v["already"].as_bool() == Some(true) => "На этот вопрос уже ответили.".into(),
            Ok(_) => "Ответ передан.".into(),
            Err(e) => format!("Не получилось: {}", clip(&format!("{e:#}"), 180)),
        }
    }

    fn pair(&self, user: i64, chat: i64, from: &Value) {
        let name = from["username"].as_str().map(|u| format!("@{u}")).or_else(|| from["first_name"].as_str().map(String::from));
        {
            let mut st = self.st.lock().unwrap();
            st.user_id = Some(user);
            st.chat_id = Some(chat);
            st.user_name = name;
            st.paired_at = Some(iso_now());
            st.sent.clear();
            st.update = None;
            st.outbox.clear();
        }
        *self.pairing.lock().unwrap() = None;
        self.save();
        tracing::info!("telegram: владелец привязан");
    }

    pub(super) fn set_offset(&self, offset: i64) {
        self.st.lock().unwrap().offset = offset;
    }
}
