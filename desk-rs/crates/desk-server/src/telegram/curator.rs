//! Кураторы пишут владельцу в бота панели (`mcp__slvs__send_telegram`), владелец отвечает реплаем.
//!
//! Исходящее: префикс «🐾 Куратор · <проект>», Markdown → HTML ([`super::render::md_html`]; Telegram
//! не разобрал — тот же текст простым), секреты скрыты ([`super::render::mask`]), тихие часы —
//! `disable_notification`. Длинное — до [`MAX_PARTS`] сообщений, длиннее — начало и весь текст
//! файлом `.md`. Каждый `message_id` → проект запоминается в `telegram.json` (последние
//! [`OUTBOX_MAX`] за [`OUTBOX_DAYS`] дней): реплай на него доходит до куратора и после перезапуска.
//!
//! Входящее (только от привязанного владельца — проверка в `on_message`): реплай на сообщение
//! куратора или просто сообщение (куратору, который писал последним) уходит в его чат тем же путём,
//! что сообщение из панели ([`crate::board::session::owner_to_curator`]), с пометкой [`MARK`]; фото и
//! документы — во вложения проекта. Ответ хода, начатого этим сообщением, уходит реплаем без служебных
//! тегов ([`Telegram::reply_turn`], вызывает `watch_curator`).

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::{Bot, BotError, OutFile};
use super::{render, retrying, Telegram};
use crate::util::now_millis;
use crate::Desk;

/// Пометка сообщения владельца из Telegram в чате куратора.
pub const MARK: &str = "[из Telegram]";
/// Сколько сообщений куратора помнить для реплаев и сколько дней.
const OUTBOX_MAX: usize = 500;
const OUTBOX_DAYS: i64 = 30;
/// Длинный текст: больше стольких сообщений — начало и файл.
const MAX_PARTS: usize = 3;
/// Подпись к фото и файлу (лимит Telegram 1024).
const CAPTION: usize = 1000;
/// Фото больше — уходит документом (лимит `sendPhoto` 10 МБ).
const MAX_PHOTO: u64 = 10 * 1024 * 1024;
/// Файл от владельца: лимит скачивания Bot API.
const MAX_IN: u64 = 20 * 1024 * 1024;
/// Ход куратора, начатый из Telegram, ждём не дольше суток.
const AWAIT_MS: i64 = 24 * 3600 * 1000;

/// Сообщение куратора в чате владельца.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Out {
    pub(super) message_id: i64,
    pub(super) project: String,
    /// мс Unix.
    at: i64,
}

/// Сообщение владельца, переданное куратору: ответ хода — реплаем на него.
#[derive(Debug, Clone)]
pub(super) struct Awaiting {
    project: String,
    /// Как оно показано в чате куратора (так его узнаёт `watch_curator`).
    display: String,
    message_id: i64,
    at: i64,
}

fn parse_error(e: &BotError) -> bool {
    matches!(e, BotError::Api(400, d) if d.contains("parse") || d.contains("entit") || d.contains("tag"))
}

impl Telegram {
    /// Почему писать некуда (бот не задан или не привязан).
    fn not_ready(&self) -> String {
        let st = self.st.lock().unwrap();
        if st.token.is_none() {
            "Telegram не настроен: токен бота задаётся в панели (Настройки → Telegram).".into()
        } else {
            "Бот Telegram не привязан к владельцу: Настройки → Telegram → «Привязать», затем /start <код> в боте.".into()
        }
    }

    fn remember(&self, pid: &str, ids: &[i64]) {
        {
            let mut st = self.st.lock().unwrap();
            let now = now_millis();
            st.outbox.extend(ids.iter().map(|&message_id| Out { message_id, project: pid.to_string(), at: now }));
            st.outbox.retain(|o| now - o.at < OUTBOX_DAYS * 86_400_000);
            let n = st.outbox.len();
            if n > OUTBOX_MAX {
                st.outbox.drain(..n - OUTBOX_MAX);
            }
        }
        self.save();
        let mut s = self.status.lock().unwrap();
        s.connected = true;
        s.last_error = None;
    }

    /// Куда отдать входящее сообщение владельца: реплай на сообщение куратора — тому куратору;
    /// не реплай (и не команда) — куратору, который писал последним. `None` — прежняя обработка.
    pub(super) fn curator_route(&self, reply_to: Option<i64>, text: &str, m: &Value) -> Option<String> {
        let st = self.st.lock().unwrap();
        match reply_to {
            Some(r) => st.outbox.iter().rev().find(|o| o.message_id == r).map(|o| o.project.clone()),
            None => {
                let content = !text.is_empty() || m.get("photo").is_some() || m.get("document").is_some();
                if !content || text.starts_with('/') {
                    return None;
                }
                st.outbox.last().map(|o| o.project.clone())
            }
        }
    }

    /// Одно сообщение: HTML, а не разобрал Telegram — простым текстом.
    async fn send_part(&self, bot: &Bot, chat: i64, html: &str, plain: &str, silent: bool, reply_to: Option<i64>) -> Result<i64, BotError> {
        match retrying(|| bot.send_message(chat, html, None, silent, reply_to, true)).await {
            Err(e) if parse_error(&e) => retrying(|| bot.send_message(chat, plain, None, silent, reply_to, false)).await,
            r => r,
        }
    }

    /// Отправить от имени куратора проекта `pid`: текст (Markdown) и файл. Ошибка — уже без секретов.
    async fn deliver(&self, desk: &Arc<Desk>, pid: &str, text: &str, file: Option<(OutFile, bool)>, reply_to: Option<i64>) -> Result<Vec<i64>, String> {
        let Some((bot, chat)) = self.ready() else { return Err(self.not_ready()) };
        let name = crate::board::project_ctx(&desk.config(), pid).map(|c| c.name).unwrap_or_else(|| pid.to_string());
        let secrets = self.known(desk);
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let text = render::mask(text.trim(), &known);
        let silent = self.st.lock().unwrap().settings.quiet_now();
        let head_plain = format!("🐾 Куратор · {name}");
        let head = format!("🐾 <b>Куратор · {}</b>", render::esc(&name));
        let fail = |e: BotError| {
            self.warn("сообщение куратора", &e);
            render::mask(&e.to_string(), &known)
        };
        let mut ids = Vec::new();
        let is_reply = reply_to.is_some();
        let mut reply_to = reply_to;
        // Короткий текст — подписью к файлу; иначе текст сообщениями, файл — после них.
        let caption_fits = file.is_some() && render::units(&head_plain) + 1 + render::units(&text) <= CAPTION;
        if !text.is_empty() && !caption_fits {
            let budget = 3900 - render::units(&head_plain) - 12;
            let mut parts = render::chunks(&text, budget);
            let mut full = None;
            if parts.len() > MAX_PARTS {
                let first = render::chunks(&text, 3000).into_iter().next().unwrap_or_default();
                parts = vec![format!("{first}\n\n… Полный текст — в файле ниже.")];
                full = Some(OutFile { name: format!("{}-{}.md", crate::uploads::safe_segment(&name), chrono::Local::now().format("%Y%m%d-%H%M%S")), mime: "text/markdown".into(), bytes: text.clone().into_bytes() });
            }
            let total = parts.len();
            for (i, p) in parts.iter().enumerate() {
                let n = if total > 1 { format!(" ({}/{total})", i + 1) } else { String::new() };
                let html = format!("{head}{n}\n{}", render::md_html(p));
                let plain = format!("{head_plain}{n}\n{p}");
                let id = self.send_part(&bot, chat, &html, &plain, silent, reply_to.take()).await.map_err(fail)?;
                ids.push(id);
            }
            if let Some(f) = full {
                let cap = format!("{head} — полный текст");
                let id = retrying(|| bot.send_file(false, chat, &f, &cap, silent, None)).await.map_err(fail)?;
                ids.push(id);
            }
        }
        if let Some((f, photo)) = file {
            let caption = if caption_fits && !text.is_empty() { format!("{head}\n{}", render::md_html(&text)) } else { head.clone() };
            let r = match retrying(|| bot.send_file(photo, chat, &f, &caption, silent, reply_to)).await {
                Err(e) if parse_error(&e) => {
                    let plain = render::esc(&format!("{head_plain}\n{text}"));
                    retrying(|| bot.send_file(photo, chat, &f, &plain, silent, reply_to)).await
                }
                r => r,
            };
            ids.push(r.map_err(fail)?);
        }
        if ids.is_empty() {
            return Err("Пустое сообщение: нужен text или path".into());
        }
        self.remember(pid, &ids);
        self.note_send(if is_reply { "reply" } else { "curator" }, pid, silent);
        Ok(ids)
    }

    /// `send_telegram` куратора: текст и необязательный файл из `roots` (правила `show_image`).
    /// Владелец в панели — не шлём (кроме хода, начатого из Telegram, и явной просьбы `owner_asked`).
    pub async fn curator_send(&self, desk: &Arc<Desk>, pid: &str, text: &str, path: Option<&str>, roots: &[PathBuf], owner_asked: bool) -> anyhow::Result<Value> {
        if self.ready().is_none() {
            anyhow::bail!("{}", self.not_ready());
        }
        let tg_turn = self.tg_turns.lock().unwrap().contains(pid);
        if !owner_asked && !tg_turn && self.owner_present() {
            tracing::info!("telegram: сообщение куратора не отправлено — владелец в панели (project={pid})");
            return Ok(json!({ "ok": true, "sent": false, "note": "The owner is at the panel right now: not sent to Telegram. Say it in your chat reply instead." }));
        }
        let file = match path.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => {
                let (full, size) = crate::shared_files::checked(p, roots, crate::shared_files::MAX_SHARE)?;
                let mime = crate::shared_files::mime_of(&full);
                let photo = ["image/png", "image/jpeg", "image/webp"].contains(&mime.as_str()) && size <= MAX_PHOTO;
                let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                Some((OutFile { name, mime, bytes: std::fs::read(&full)? }, photo))
            }
            None => None,
        };
        let ids = self.deliver(desk, pid, text, file, None).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(json!({ "ok": true, "sent": true, "message_id": ids[0], "message_ids": ids }))
    }

    /// Ответ владельцу на сообщение `reply_to` (без префикса куратора — служебная строка).
    async fn answer(&self, desk: &Arc<Desk>, bot: &Bot, chat: i64, reply_to: Option<i64>, text: &str) {
        let secrets = self.known(desk);
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        if let Err(e) = bot.send_message(chat, &render::mask(text, &known), None, true, reply_to, false).await {
            self.warn("ответ владельцу", &e);
        }
    }

    /// Сообщение владельца → куратору проекта `pid`: файлы во вложения, текст с пометкой [`MARK`].
    pub(super) async fn to_curator(&self, desk: &Arc<Desk>, bot: &Bot, chat: i64, m: &Value, pid: &str) {
        let mid = m["message_id"].as_i64();
        if crate::board::project_ctx(&desk.config(), pid).is_none() {
            return self.answer(desk, bot, chat, mid, "Этого проекта в панели уже нет — сообщение не передано.").await;
        }
        let text = m["text"].as_str().or_else(|| m["caption"].as_str()).unwrap_or("").trim();
        let mut incoming: Vec<(String, String)> = Vec::new();
        if let Some(best) = m["photo"].as_array().and_then(|p| p.last()) {
            if let Some(id) = best["file_id"].as_str() {
                incoming.push((id.to_string(), format!("photo-{}.jpg", mid.unwrap_or(0))));
            }
        }
        if let Some(id) = m["document"]["file_id"].as_str() {
            incoming.push((id.to_string(), m["document"]["file_name"].as_str().unwrap_or("file").to_string()));
        }
        let mut files = Vec::new();
        let mut problems = Vec::new();
        for (id, name) in incoming {
            let saved = match bot.download(&id, MAX_IN).await {
                Ok(bytes) => save_upload(desk, pid, &name, &bytes).map_err(|e| e.to_string()),
                Err(e) => {
                    self.warn("файл из Telegram", &e);
                    Err(e.to_string())
                }
            };
            match saved {
                Ok(p) => files.push(p),
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        if text.is_empty() && files.is_empty() {
            let why = if problems.is_empty() { "Пустое сообщение: напишите текст или пришлите фото/файл реплаем на сообщение куратора.".to_string() } else { format!("Файл не получен: {}", problems.join("; ")) };
            return self.answer(desk, bot, chat, mid, &why).await;
        }
        let display = if text.is_empty() { MARK.to_string() } else { format!("{MARK} {text}") };
        if let Some(id) = mid {
            let now = now_millis();
            let mut a = self.awaiting.lock().unwrap();
            a.retain(|w| now - w.at < AWAIT_MS);
            a.push(Awaiting { project: pid.to_string(), display: display.clone(), message_id: id, at: now });
            let n = a.len();
            if n > 50 {
                a.drain(..n - 50);
            }
        }
        match crate::board::session::owner_to_curator(desk, pid, &display, &files).await {
            Ok(_) => {
                if let Some(id) = mid {
                    if let Err(e) = bot.react(chat, id, "👀").await {
                        tracing::debug!("telegram: реакция не поставлена: {e}");
                    }
                }
                if !problems.is_empty() {
                    self.answer(desk, bot, chat, mid, &format!("Передано куратору, но без файлов: {}", problems.join("; "))).await;
                }
            }
            Err(e) => {
                if let Some(id) = mid {
                    self.awaiting.lock().unwrap().retain(|w| w.message_id != id);
                }
                self.answer(desk, bot, chat, mid, &format!("Не получилось передать куратору: {}", super::clip(&format!("{e:#}"), 300))).await;
            }
        }
    }

    /// В чате куратора `pid` появилось (дошло до модели) сообщение `display`: если оно из Telegram —
    /// `message_id` сообщения владельца, на который ответить итогом хода.
    pub fn take_turn(&self, pid: &str, display: &str) -> Option<i64> {
        if !display.starts_with(MARK) {
            return None;
        }
        let mut a = self.awaiting.lock().unwrap();
        let i = a.iter().position(|w| w.project == pid && w.display == display)?;
        self.tg_turns.lock().unwrap().insert(pid.to_string());
        Some(a.remove(i).message_id)
    }

    /// Итог хода куратора, начатого из Telegram, — реплаем на сообщение владельца, без разметки сборки.
    pub async fn reply_turn(&self, desk: &Arc<Desk>, pid: &str, reply_to: i64, text: &str, failed: bool) {
        self.tg_turns.lock().unwrap().remove(pid);
        let clean = crate::ext::clean_reply(text);
        let body = match clean.trim() {
            "" if failed => "Ход куратора закончился ошибкой — подробности в панели.".to_string(),
            "" => "Куратор закончил ход без текстового ответа.".to_string(),
            t => t.to_string(),
        };
        if let Err(e) = self.deliver(desk, pid, &body, None, Some(reply_to)).await {
            tracing::warn!("telegram: ответ куратора не отправлен: {e}");
        }
    }
}

/// Файл владельца из Telegram — во вложения проекта (`uploads/<проект>/`), путь — для сообщения.
fn save_upload(desk: &Desk, pid: &str, name: &str, bytes: &[u8]) -> std::io::Result<String> {
    let dir = crate::uploads::ensure_uploads_dir(&desk.paths.data_dir, pid)?;
    let path = dir.join(format!("tg-{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S%3f"), crate::uploads::safe_segment(name)));
    std::fs::write(&path, bytes)?;
    Ok(path.to_string_lossy().into_owned())
}
