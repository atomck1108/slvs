//! Сверка сообщений с реестром карточек: новые отправить, изменившиеся поправить, решённые закрыть.

use super::*;

impl Telegram {
    // ---------- сверка с реестром ----------

    /// Сообщения ↔ карточки: новые отправить, изменившиеся поправить, решённые закрыть.
    pub async fn reconcile(&self, desk: &Arc<Desk>) {
        let _g = self.sync_lock.lock().await;
        let Some((bot, chat)) = self.ready() else { return };
        let settings = self.st.lock().unwrap().settings.clone();
        let secrets = self.known(desk);
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let pending = desk.approvals.pending();
        let quiet = settings.quiet_now();
        let present = self.owner_present();
        let now = now_millis();
        for a in &pending {
            let sent = self.st.lock().unwrap().sent.iter().find(|s| s.id == a.id).cloned();
            // Новую — только когда не решили за задержку и владельца нет в панели (`noise`).
            if sent.is_none() && (!settings.kind_on(a.kind) || !noise::release(noise::created_ms(&a.created_at), now, &settings, present)) {
                continue;
            }
            // Отчёт за сутки — всегда без звука.
            let report = a.kind == ApprovalKind::Report;
            let silent = quiet || report;
            let qs = if a.kind == ApprovalKind::Digest { desk.board.decisions.of_digest(&a.id) } else { vec![] };
            let picks = self.picks.lock().unwrap().get(&a.id).cloned().unwrap_or_default();
            let r = render::render(a, &qs, &picks, settings.danger, &settings.panel_url, &known);
            let hash = hash_of(&r);
            let markup = self.markup(&a.id, &r.rows);
            match sent {
                Some(s) if s.hash == hash => {}
                Some(s) => match retrying(|| bot.edit_text(chat, s.message_id, &r.text, markup.clone(), true)).await {
                    Ok(()) => self.update_sent(&a.id, |x| {
                        x.hash = hash;
                        x.text = r.text.clone();
                        x.html = true;
                    }),
                    Err(e) => self.warn("правка сообщения", &e),
                },
                None => match retrying(|| bot.send_message(chat, &r.text, Some(markup.clone()), silent, None, true)).await {
                    Ok(mid) => {
                        self.st.lock().unwrap().sent.push(Sent { id: a.id.clone(), message_id: mid, text: r.text.clone(), hash, html: true });
                        self.save();
                        self.note_send(if report { "report" } else { "card" }, &a.project_id, silent);
                        let mut s = self.status.lock().unwrap();
                        s.connected = true;
                        s.last_error = None;
                    }
                    Err(e) => {
                        self.warn("сообщение о карточке", &e);
                        if matches!(e, BotError::Network(_) | BotError::Unauthorized | BotError::Retry(_)) {
                            return;
                        }
                    }
                },
            }
        }
        let open: HashSet<&str> = pending.iter().map(|a| a.id.as_str()).collect();
        let closed: Vec<Sent> = self.st.lock().unwrap().sent.iter().filter(|s| !open.contains(s.id.as_str())).cloned().collect();
        for s in closed {
            let a = desk.approvals.get(&s.id);
            let line = render::resolved_line(a.as_ref());
            let text = format!("{}\n\n{}", s.text, if s.html { render::esc(&line) } else { line });
            match retrying(|| bot.edit_text(chat, s.message_id, &text, no_buttons(), s.html)).await {
                // Сообщение удалили в Telegram или оно слишком старое — тоже больше не следим.
                Ok(()) | Err(BotError::Api(..)) => {
                    self.st.lock().unwrap().sent.retain(|x| x.id != s.id);
                    self.forget(&s.id);
                    self.save();
                }
                Err(e) => {
                    self.warn("правка решённой карточки", &e);
                    return;
                }
            }
        }
    }

    fn update_sent(&self, id: &str, f: impl FnOnce(&mut Sent)) {
        if let Some(s) = self.st.lock().unwrap().sent.iter_mut().find(|s| s.id == id) {
            f(s);
        }
        self.save();
    }
}
