//! Мини-чат с компаньоном (окно на рабочем столе): владелец пишет аватару напрямую. Контекст — только
//! история этого мини-чата (`DATA_DIR/companion/chat.json`), персонаж, стиль голоса, симпатия и
//! несколько фактов о хозяине; чат куратора, его сессия и ход не трогаются. Команд нет: только разговор
//! с аватаром. Модель своя (`chat_models`): выбранная в настройках, иначе дешёвая открытая из списка
//! CLIProxy, запасные — модели живых реплик инициативы. Теги ответа — как у куратора: эмоция и
//! движение играет веб, наряд, фон и симпатию применяет сервер (`on_reply`, `on_turn_end`).
//!
//! Долгая память: с эмбеддингами BotHub (`crate::embed`) к последним [`CONTEXT`] сообщениям
//! добавляются до [`RECALL`] более старых и факты о хозяине, близкие по смыслу к новому сообщению
//! (векторы — в `DATA_DIR/companion/chat.vec.json`). Без них — только последние сообщения.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::Json;
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

/// Сколько сообщений хранить и сколько последних отдавать модели.
pub const KEEP: usize = 100;
pub const CONTEXT: usize = 20;
/// Сколько старых сообщений (за пределами `CONTEXT`), близких к теме, подмешивать.
pub const RECALL: usize = 3;
/// Сколько фактов о хозяине, близких к теме, ставить первыми.
pub const RECALL_FACTS: usize = 2;
const RECALL_CHARS: usize = 300;
/// Длиннее сообщение владельца не принимаем, ответ модели обрезаем.
pub const MAX_TEXT: usize = 2000;
const MAX_REPLY: usize = 1200;
/// Лимит токенов ответа мини-чата.
const REPLY_TOKENS: u32 = 1500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// `owner` — хозяин, `avatar` — компаньон.
    pub role: String,
    pub text: String,
    pub ts: String,
    /// Модель, которая ответила (у строк компаньона).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    items: Vec<Line>,
}

fn file(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("chat.json")
}

pub fn load(data_dir: &Path) -> Vec<Line> {
    std::fs::read_to_string(file(data_dir)).ok().and_then(|t| serde_json::from_str::<Store>(&t).ok()).map(|s| s.items).unwrap_or_default()
}

fn save(data_dir: &Path, items: &[Line]) -> std::io::Result<()> {
    let from = items.len().saturating_sub(KEEP);
    crate::util::write_atomic(&file(data_dir), serde_json::to_string_pretty(&json!({ "items": &items[from..] })).unwrap_or_default())
}

/// Системный промпт мини-чата: кто аватар, какие теги можно, персонаж, стиль, симпатия, факты.
pub fn system_prompt(s: &super::Settings, style: &str, level: i32, open_motions: &[String], outfits: &[String], facts: Option<&str>) -> String {
    let mut p = format!(
        "You are the 3D companion avatar of the S.L.V.S. developer panel, chatting with your owner directly in a small window on their desktop. This chat is separate from the curator's work chat: you do not see tasks, files or the board and do not run anything — do not invent project facts or promise work; if the owner asks for work, suggest writing to the curator in the panel. Reply in Russian, one to three short spoken sentences, plain text without markdown. You may start the reply with one emotion tag [{}] and/or one motion tag [motion:NAME] (NAME: {}). When the owner asks you to turn (turn around, show your back, stand sideways, face him) add [turn:DIR] (DIR: front, back, left, right or degrees -180..180, positive = towards your left). When the owner asks you to change clothes put [outfit:NAME] (NAME: {}). Affection (how you feel about the owner, 0–{}): now {level}; when the owner is friendly or praises you end the reply with [affection:+N], when rude — [affection:-N] (N 1–{}); otherwise no tag. Let the level colour your tone.",
        super::EMOTIONS.join("|"),
        open_motions.join(", "),
        outfits.join(", "),
        super::affection::MAX,
        super::affection::MAX_STEP,
    );
    let c = super::character_line(s);
    if !c.is_empty() {
        p.push_str(&c);
    }
    let style = style.trim();
    if !style.is_empty() {
        p.push_str(&format!("\nAvatar voice style (set by the owner): {style}"));
    }
    if let Some(f) = facts.filter(|f| !f.trim().is_empty()) {
        p.push_str(&format!("\n{f}"));
    }
    p
}

/// Что вспомнить к новому сообщению: старые строки (по порядку) и номера фактов, близкие по смыслу.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Recall {
    pub lines: Vec<Line>,
    pub facts: Vec<usize>,
}

/// Старые сообщения (раньше последних [`CONTEXT`]) и факты, близкие к последнему сообщению хозяина.
/// Без эмбеддингов (нет ключа BotHub) или при сбое — пусто.
pub async fn recall(desk: &Desk, history: &[Line], facts: &[String]) -> Recall {
    let Some(query) = history.last().filter(|l| l.role == "owner").map(|l| l.text.clone()) else { return Recall::default() };
    let old = &history[..history.len().saturating_sub(CONTEXT)];
    if old.is_empty() && facts.is_empty() {
        return Recall::default();
    }
    let Some(e) = crate::embed::get(desk).await else { return Recall::default() };
    let texts: Vec<String> = old.iter().map(|l| l.text.clone()).chain(facts.iter().cloned()).collect();
    let cache = super::dir(&desk.paths.data_dir).join("chat.vec.json");
    let Some(docs) = crate::embed::vectors(&*e, &cache, crate::embed::Kind::Doc, &texts).await else { return Recall::default() };
    let Some(q) = crate::embed::one(&*e, crate::embed::Kind::Query, &query).await else { return Recall::default() };
    let ranked: Vec<(usize, f32)> = crate::embed::rank(&q, &docs).into_iter().filter(|(_, s)| *s >= crate::embed::RELATED).collect();
    let mut lines: Vec<usize> = ranked.iter().filter(|(i, _)| *i < old.len()).take(RECALL).map(|(i, _)| *i).collect();
    lines.sort_unstable();
    let facts = ranked.iter().filter(|(i, _)| *i >= old.len()).take(RECALL_FACTS).map(|(i, _)| i - old.len()).collect();
    Recall { lines: lines.into_iter().map(|i| old[i].clone()).collect(), facts }
}

/// Блок системного промпта со старыми сообщениями по теме; нечего вспомнить — пусто.
pub fn recall_block(lines: &[Line]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let body: Vec<String> = lines
        .iter()
        .map(|l| {
            let who = if l.role == "owner" { "owner" } else { "you" };
            let day = l.ts.get(..10).unwrap_or_default();
            let text: String = l.text.chars().take(RECALL_CHARS).collect();
            format!("- {who} ({day}): {text}")
        })
        .collect();
    format!("\nEarlier in this chat, on the current topic (older messages; recall them only if it fits):\n{}", body.join("\n"))
}

/// Сообщения для модели: системный промпт и последние `CONTEXT` строк мини-чата.
pub fn messages(system: &str, history: &[Line]) -> Vec<Value> {
    let from = history.len().saturating_sub(CONTEXT);
    std::iter::once(json!({ "role": "system", "content": system }))
        .chain(history[from..].iter().map(|l| json!({ "role": if l.role == "owner" { "user" } else { "assistant" }, "content": l.text })))
        .collect()
}

static SAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\[say:\s*([^\[\]\n]*)\]").expect("regex"));

/// Ответ, оборванный по `max_tokens`, — до конца последнего предложения; без конца предложения —
/// обрубок с «…» (в чате лучше, чем ничего).
pub fn finish_reply(text: &str, cut: bool) -> String {
    if !cut {
        return text.to_string();
    }
    super::initiative::finish_cut(text).unwrap_or_else(|| text.trim_end().to_string() + "…")
}

/// Ответ модели для мини-чата: `[say: …]` раскрываются в текст, теги из середины строки — на её края
/// (`reply::hoist`), пробелы схлопываются, длина ограничена.
pub fn clean_reply(text: &str) -> Option<String> {
    let t = SAY.replace_all(text.trim(), "$1");
    let t: String = t.lines().map(str::trim).filter(|l| !l.is_empty()).map(super::reply::hoist).collect::<Vec<_>>().join("\n");
    if t.is_empty() {
        return None;
    }
    let mut out: String = t.chars().take(MAX_REPLY).collect();
    if t.chars().count() > MAX_REPLY {
        out = out.trim_end().to_string() + "…";
    }
    Some(out)
}

pub async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(json!({ "items": load(&desk.paths.data_dir) }))
}

pub async fn route_delete(State(desk): State<AppState>) -> Result<Json<Value>, ApiError> {
    let f = file(&desk.paths.data_dir);
    if f.exists() {
        std::fs::remove_file(&f).map_err(|e| ApiError::new(500, format!("История не удалена: {e}")))?;
    }
    Ok(Json(json!({ "items": [] })))
}

#[derive(Deserialize)]
struct SendBody {
    text: String,
    #[serde(default)]
    project: String,
}

/// Проект для стиля, фактов и моделей: присланный страницей, иначе первый из списка проектов.
pub(super) fn project_of(desk: &Desk, asked: &str) -> String {
    let asked = asked.trim();
    let store = crate::project_store::store_shared(&desk.paths.data_dir);
    let ids: Vec<String> = store
        .as_ref()
        .and_then(|s| s["projects"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p["id"].as_str().map(str::to_string))
        .collect();
    if !asked.is_empty() && (ids.is_empty() || ids.iter().any(|i| i == asked)) {
        return asked.to_string();
    }
    ids.into_iter().next().unwrap_or_else(|| asked.to_string())
}

/// Модели мини-чата по порядку: выбранная владельцем, иначе две дешёвые открытые из CLIProxy
/// (доступные, маленькие первыми, `models::pick_open`); за ними запасные — модели инициативы.
/// Общий выбор и для реплик на касания (`touch_line.rs`).
pub(crate) async fn chat_models(desk: &Arc<Desk>, pid: &str, chosen: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if !chosen.trim().is_empty() {
        out.push(chosen.trim().to_string());
    } else if let Ok(info) = crate::models::model_list(desk, false).await {
        let ids: Vec<String> = info.models.iter().filter(|m| m.available && m.exhausted.is_none()).map(|m| m.id.clone()).collect();
        out.extend(crate::models::pick_open(&ids).into_iter().take(2));
    }
    for m in super::initiative::cheap_models(desk, pid).await {
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

async fn reply(desk: &Arc<Desk>, pid: &str, history: &[Line]) -> Result<(String, String), String> {
    let dd = &desk.paths.data_dir;
    let s = super::load(dd);
    let (style, _) = crate::board::style::get(desk, pid);
    let level = super::affection::load(dd, Utc::now()).level;
    let open: Vec<String> = super::all_motions(dd).into_iter().filter(|m| super::affection::unlocked(m, level)).collect();
    let all_facts = super::owner::facts(desk, pid);
    // Сеть не держит ответ: не успели вспомнить — как без эмбеддингов.
    let memory = tokio::time::timeout(crate::embed::BUDGET, recall(desk, history, &all_facts)).await.unwrap_or_default();
    let facts = super::owner::turn_line_about(&all_facts, chrono::Local::now().date_naive(), &memory.facts);
    let mut system = system_prompt(&s, &style, level, &open, &super::wardrobe::outfit_names(dd), facts.as_deref());
    system.push_str(&recall_block(&memory.lines));
    let target = crate::cliproxy::cliproxy_target(&*desk.env).map_err(|e| format!("Нет CLIProxy: {e}"))?;
    let models = chat_models(desk, pid, &s.chat_model).await;
    if models.is_empty() {
        return Err("Нет модели для мини-чата: выберите её в «Вид» → «Компаньон»".into());
    }
    let msgs = messages(&system, history);
    let mut last = String::from("пустой ответ");
    for m in &models {
        // По-русски токен — 2–4 знака, у части моделей в лимит идут и рассуждения: 400 обрывали
        // ответ посреди слова. С запасом на MAX_REPLY знаков.
        let body = json!({ "model": m, "max_tokens": REPLY_TOKENS, "temperature": 0.9, "messages": msgs });
        match crate::model_router::ask_full(&desk.http, &target.base_url, &target.token, &body, Duration::from_secs(40)).await {
            Ok((text, cut)) => {
                if let Some(t) = clean_reply(&finish_reply(&text, cut)) {
                    return Ok((t, m.clone()));
                }
            }
            Err(e) => last = format!("{e:#}"),
        }
    }
    Err(format!("Модель не ответила: {last}"))
}

/// Сообщение владельца → ответ компаньона. История пишется и при ошибке модели (сообщение не теряется).
pub async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let b: SendBody = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = desk.paths.data_dir.clone();
    if !super::enabled(&dd) {
        return Err(ApiError::new(409, "Компаньон выключен"));
    }
    let text = b.text.trim();
    if text.is_empty() {
        return Err(ApiError::new(400, "Пустое сообщение"));
    }
    if text.chars().count() > MAX_TEXT {
        return Err(ApiError::new(400, format!("Сообщение длиннее {MAX_TEXT} символов")));
    }
    let pid = project_of(&desk, &b.project);
    let mut items = load(&dd);
    items.push(Line { role: "owner".into(), text: text.to_string(), ts: Utc::now().to_rfc3339(), model: String::new() });
    super::on_owner(&desk);
    let res = reply(&desk, &pid, &items).await;
    let answer = match res {
        Ok((t, model)) => {
            let line = Line { role: "avatar".into(), text: t.clone(), ts: Utc::now().to_rfc3339(), model: model.clone() };
            items.push(line.clone());
            let deltas = super::on_reply(&desk, &t);
            super::on_turn_end(&desk, &deltas);
            Ok((line, model))
        }
        Err(e) => Err(e),
    };
    save(&dd, &items).map_err(|e| ApiError::new(500, format!("История не записана: {e}")))?;
    match answer {
        Ok((line, model)) => Ok(Json(json!({ "reply": line, "model": model, "items": items[items.len().saturating_sub(KEEP)..] }))),
        Err(e) => {
            tracing::info!("компаньон: мини-чат без ответа: {e}");
            Err(ApiError::new(503, e))
        }
    }
}
