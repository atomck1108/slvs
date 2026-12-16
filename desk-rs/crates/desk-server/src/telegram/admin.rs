//! Настройки бота: статус, токен, привязка, тихие часы и проверка («Проверить»).

use super::*;

impl Telegram {
    // ---------- настройки ----------

    pub fn status_json(&self) -> Value {
        let st = self.st.lock().unwrap().clone();
        let status = self.status.lock().unwrap().clone();
        let pairing = self.pairing.lock().unwrap().clone().filter(|(_, exp)| now_millis() < *exp);
        let link = |code: &str| status.bot.as_ref().map(|b| format!("https://t.me/{b}?start={code}"));
        json!({
            "tokenSet": st.token.is_some(),
            "bot": status.bot,
            "connected": status.connected,
            "lastError": status.last_error,
            "ignored": status.ignored,
            "paired": st.chat_id.map(|_| json!({ "name": st.user_name, "at": st.paired_at })),
            "pairing": pairing.map(|(code, exp)| json!({
                "code": code,
                "command": format!("/start {code}"),
                "link": link(&code),
                "expiresAt": chrono::DateTime::from_timestamp_millis(exp).map(|t| t.to_rfc3339()),
            })),
            "open": st.sent.len(),
            "settings": st.settings,
            "kinds": KINDS.iter().map(|(id, label)| json!({ "id": id, "label": label, "default": kind_default(id) })).collect::<Vec<_>>(),
            "sentDay": self.sent_day(),
            "ownerPresent": self.owner_present(),
        })
    }

    /// Новый токен (пустой — убрать). Другой бот — привязка сбрасывается.
    pub fn set_token(&self, token: &str) -> Result<(), &'static str> {
        let token = token.trim();
        {
            let mut st = self.st.lock().unwrap();
            if token.is_empty() {
                st.token = None;
            } else {
                if !valid_token(token) {
                    return Err("Это не похоже на токен бота (вида 123456:ABC…) — его выдаёт @BotFather");
                }
                let bot_id = |t: &str| t.split(':').next().unwrap_or("").to_string();
                if st.token.as_deref().map(bot_id) != Some(bot_id(token)) {
                    st.chat_id = None;
                    st.user_id = None;
                    st.user_name = None;
                    st.paired_at = None;
                    st.offset = 0;
                    st.sent.clear();
                    st.outbox.clear();
                }
                st.token = Some(token.to_string());
            }
        }
        *self.status.lock().unwrap() = Status::default();
        self.tokens.lock().unwrap().clear();
        self.save();
        self.restart();
        Ok(())
    }

    pub fn start_pairing(&self) -> Option<String> {
        self.st.lock().unwrap().token.as_ref()?;
        let code = pair_code();
        *self.pairing.lock().unwrap() = Some((code.clone(), now_millis() + PAIR_TTL_MS));
        Some(code)
    }

    pub fn unpair(&self) {
        {
            let mut st = self.st.lock().unwrap();
            st.chat_id = None;
            st.user_id = None;
            st.user_name = None;
            st.paired_at = None;
            st.sent.clear();
            st.update = None;
            st.outbox.clear();
        }
        self.tokens.lock().unwrap().clear();
        self.awaiting.lock().unwrap().clear();
        self.save();
    }

    pub fn set_settings(&self, s: Settings) {
        self.st.lock().unwrap().settings = s;
        self.save();
        self.poke.notify_one();
    }

    pub(super) async fn refresh_bot(&self) -> Result<String, BotError> {
        let bot = self.bot().ok_or(BotError::Unauthorized)?;
        let me = bot.get_me().await?;
        let name = me["username"].as_str().unwrap_or("").to_string();
        self.status.lock().unwrap().bot = Some(name.clone());
        Ok(name)
    }

    /// «Проверить»: бот отвечает и, если привязано, приходит тестовое сообщение.
    pub async fn test(&self) -> Result<Value, String> {
        let fail = |e: BotError| {
            self.warn("проверка", &e);
            e.to_string()
        };
        let name = self.refresh_bot().await.map_err(fail)?;
        let Some((bot, chat)) = self.ready() else { return Ok(json!({ "ok": true, "bot": name, "sent": false })) };
        bot.send_message(chat, "S.L.V.S.: проверка связи ✓ Карточки «Ждут решения» и сообщения кураторов будут приходить сюда.", None, false, None, false).await.map_err(fail)?;
        Ok(json!({ "ok": true, "bot": name, "sent": true }))
    }
}
