//! Несколько методов Telegram Bot API поверх `reqwest`: `getMe`, `getUpdates`, `sendMessage`,
//! `editMessageText`, `editMessageReplyMarkup`, `answerCallbackQuery`, `sendPhoto`/`sendDocument`,
//! `getFile` (+ скачивание), `setMessageReaction`. Токен — только в пути запроса;
//! в ошибки он не попадает (`without_url`, [`super::render::mask`]).

use std::time::Duration;

use serde_json::{json, Value};

/// Ошибка вызова: что делать дальше решает вызывающий.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotError {
    /// 429: подождать `retry_after` секунд.
    Retry(u64),
    /// Токен не принят (401/404 на `/bot<токен>/…`).
    Unauthorized,
    /// Сеть, таймаут, 5xx: повторить с паузой.
    Network(String),
    /// Ответ API с ошибкой (400 и т. п.).
    Api(i64, String),
}

impl std::fmt::Display for BotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BotError::Retry(s) => write!(f, "Telegram просит подождать {s} с"),
            BotError::Unauthorized => write!(f, "Telegram не принял токен бота"),
            BotError::Network(e) => write!(f, "нет связи с Telegram: {e}"),
            BotError::Api(code, d) => write!(f, "Telegram ответил {code}: {d}"),
        }
    }
}

#[derive(Clone)]
pub struct Bot {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Bot {
    pub fn new(http: reqwest::Client, base: &str, token: &str) -> Bot {
        Bot { http, base: base.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    /// Вызов метода; `wait` — сколько ждать ответа сверх обычного (длинный опрос).
    pub async fn call(&self, method: &str, body: Value, wait: Duration) -> Result<Value, BotError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        self.finish(self.http.post(url).timeout(Duration::from_secs(20) + wait).json(&body)).await
    }

    fn net_error(&self, e: reqwest::Error) -> BotError {
        BotError::Network(super::render::mask(&e.without_url().to_string(), &[&self.token]))
    }

    async fn finish(&self, req: reqwest::RequestBuilder) -> Result<Value, BotError> {
        let res = req.send().await.map_err(|e| self.net_error(e))?;
        let status = res.status().as_u16();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if v["ok"].as_bool() == Some(true) {
            return Ok(v["result"].clone());
        }
        let code = v["error_code"].as_i64().unwrap_or(status as i64);
        let desc = super::render::mask(v["description"].as_str().unwrap_or(""), &[&self.token]);
        match code {
            429 => Err(BotError::Retry(v["parameters"]["retry_after"].as_u64().unwrap_or(5).clamp(1, 300))),
            401 | 404 => Err(BotError::Unauthorized),
            c if c >= 500 || status >= 500 || v.is_null() => Err(BotError::Network(format!("HTTP {status}"))),
            c => Err(BotError::Api(c, desc)),
        }
    }

    pub async fn get_me(&self) -> Result<Value, BotError> {
        self.call("getMe", json!({}), Duration::ZERO).await
    }

    /// Длинный опрос: обновления после `offset`, ждать до `timeout` секунд.
    pub async fn get_updates(&self, offset: i64, timeout: u64) -> Result<Vec<Value>, BotError> {
        let body = json!({ "offset": offset, "timeout": timeout, "allowed_updates": ["message", "callback_query"] });
        let v = self.call("getUpdates", body, Duration::from_secs(timeout)).await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// Новое сообщение; возвращает его `message_id`.
    /// `html` — текст размечен для `parse_mode: HTML` (карточки), иначе — простой текст.
    pub async fn send_message(&self, chat: i64, text: &str, markup: Option<Value>, silent: bool, reply_to: Option<i64>, html: bool) -> Result<i64, BotError> {
        let mut body = json!({ "chat_id": chat, "text": text, "disable_notification": silent, "link_preview_options": { "is_disabled": true } });
        if html {
            body["parse_mode"] = json!("HTML");
        }
        if let Some(m) = markup {
            body["reply_markup"] = m;
        }
        if let Some(r) = reply_to {
            body["reply_parameters"] = json!({ "message_id": r, "allow_sending_without_reply": true });
        }
        let v = self.call("sendMessage", body, Duration::ZERO).await?;
        v["message_id"].as_i64().ok_or_else(|| BotError::Api(0, "нет message_id".into()))
    }

    /// Новый текст и кнопки (пустой `inline_keyboard` — кнопки убрать). «Не изменилось» — не ошибка.
    pub async fn edit_text(&self, chat: i64, message: i64, text: &str, markup: Value, html: bool) -> Result<(), BotError> {
        let mut body = json!({ "chat_id": chat, "message_id": message, "text": text, "reply_markup": markup, "link_preview_options": { "is_disabled": true } });
        if html {
            body["parse_mode"] = json!("HTML");
        }
        not_modified_ok(self.call("editMessageText", body, Duration::ZERO).await)
    }

    pub async fn answer_callback(&self, id: &str, text: &str) -> Result<(), BotError> {
        self.call("answerCallbackQuery", json!({ "callback_query_id": id, "text": text }), Duration::ZERO).await.map(|_| ())
    }

    /// Файл сообщением: `sendPhoto` (поле `photo`) или `sendDocument` (поле `document`), multipart.
    /// `caption` — HTML (`parse_mode`); возвращает `message_id`.
    pub async fn send_file(&self, photo: bool, chat: i64, file: &OutFile, caption: &str, silent: bool, reply_to: Option<i64>) -> Result<i64, BotError> {
        let (method, field) = if photo { ("sendPhoto", "photo") } else { ("sendDocument", "document") };
        let part = reqwest::multipart::Part::bytes(file.bytes.clone()).file_name(file.name.clone()).mime_str(&file.mime).map_err(|e| self.net_error(e))?;
        let mut form = reqwest::multipart::Form::new().text("chat_id", chat.to_string()).text("disable_notification", silent.to_string()).part(field, part);
        if !caption.is_empty() {
            form = form.text("caption", caption.to_string()).text("parse_mode", "HTML");
        }
        if let Some(r) = reply_to {
            form = form.text("reply_parameters", json!({ "message_id": r, "allow_sending_without_reply": true }).to_string());
        }
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let v = self.finish(self.http.post(url).timeout(Duration::from_secs(120)).multipart(form)).await?;
        v["message_id"].as_i64().ok_or_else(|| BotError::Api(0, "нет message_id".into()))
    }

    /// Скачать файл из сообщения (`getFile` + `/file/bot<токен>/<путь>`), не больше `max` байт.
    pub async fn download(&self, file_id: &str, max: u64) -> Result<Vec<u8>, BotError> {
        let v = self.call("getFile", json!({ "file_id": file_id }), Duration::ZERO).await?;
        if v["file_size"].as_u64().is_some_and(|n| n > max) {
            return Err(BotError::Api(400, format!("файл больше {} МБ", max / 1024 / 1024)));
        }
        let path = v["file_path"].as_str().ok_or_else(|| BotError::Api(0, "нет file_path".into()))?;
        let url = format!("{}/file/bot{}/{path}", self.base, self.token);
        let res = self.http.get(url).timeout(Duration::from_secs(120)).send().await.map_err(|e| self.net_error(e))?;
        if !res.status().is_success() {
            return Err(BotError::Network(format!("HTTP {}", res.status().as_u16())));
        }
        let bytes = res.bytes().await.map_err(|e| self.net_error(e))?;
        if bytes.len() as u64 > max {
            return Err(BotError::Api(400, format!("файл больше {} МБ", max / 1024 / 1024)));
        }
        Ok(bytes.to_vec())
    }

    /// Реакция на сообщение («принято»); ошибки не важны вызывающему.
    pub async fn react(&self, chat: i64, message: i64, emoji: &str) -> Result<(), BotError> {
        let body = json!({ "chat_id": chat, "message_id": message, "reaction": [{ "type": "emoji", "emoji": emoji }] });
        self.call("setMessageReaction", body, Duration::ZERO).await.map(|_| ())
    }
}

/// Файл для `sendPhoto` / `sendDocument`.
#[derive(Debug, Clone)]
pub struct OutFile {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

fn not_modified_ok(r: Result<Value, BotError>) -> Result<(), BotError> {
    match r {
        Ok(_) => Ok(()),
        Err(BotError::Api(400, d)) if d.contains("not modified") => Ok(()),
        Err(e) => Err(e),
    }
}
