//! Компаньон куратора: 3D-аватар VRM в чате куратора (визуальная часть, веб — `web/src/companion/`).
//!
//! Встроенной модели нет: модель есть, только если владелец сам её загрузил (`custom.vrm` или
//! `outfits/*.vrm`, [`has_model`]). Без модели компаньон выключен, что бы ни лежало в настройках.
//!
//! Хранится в `DATA_DIR/companion/`:
//! - `settings.json` — `{ enabled, modelName, name, personality, speech, outfit, background }`,
//!   по умолчанию выключен;
//! - `affection.json` — симпатия к владельцу (`affection.rs`);
//! - `custom.vrm` — своя модель владельца (наряд `custom`), `outfits/<имя>.vrm` — свои наряды,
//!   `backgrounds/<имя>.<png|jpg|webp>` — свои фоны (`wardrobe.rs`);
//! - `motions/<имя>.vrma` — загруженные движения VRM Animation;
//! - `voice/` — локальный голос Piper (программа и голоса, `voice.rs`); настройки голоса — поле
//!   `voice` в `settings.json` (вкл/выкл и громкость — на устройстве, по умолчанию выключен);
//! - `stt/` — распознавание речи для разговора голосом (whisper.cpp и модели, `stt.rs`); движок —
//!   поле `stt` в `settings.json` (вкл/выкл и режим — на устройстве, по умолчанию выключен).
//!
//! Включённый компаньон добавляет в системный промпт куратора персонажа и правило про теги
//! (`prompt_block`), а в начало каждого хода — блок «[КОМПАНЬОН]» с симпатией, открытыми
//! движениями, нарядами и фонами (`turn_block`); выключенный — промпт как раньше. Теги
//! `[affection]`, `[outfit]`, `[bg]` из ответа куратора применяет сервер (`on_reply`); касания
//! аватара меняют симпатию через `POST /api/companion/touch` (с лимитом, `affection.rs`).

pub mod affection;
pub mod chat;
pub mod initiative;
pub mod owner;
pub mod reply;
pub mod stt;
pub mod touch_line;
pub mod voice;
pub mod wardrobe;

use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::types::DeskEvent;
use crate::util::write_atomic;
use crate::Desk;

/// Эмоции VRM, которые понимает аватар (`[happy]` в начале абзаца).
pub const EMOTIONS: [&str; 6] = ["neutral", "happy", "angry", "sad", "relaxed", "surprised"];
/// Встроенные движения (процедурные, `web/src/companion/motions.ts`): работают без файлов.
pub const BUILTIN_MOTIONS: [&str; 58] = ["wave", "nod", "shake", "bow", "cheer", "think", "shy", "stretch", "dance", "heart", "sit", "jump", "clap", "salute", "peace", "wink", "kiss", "shrug", "facepalm", "yawn", "spin", "point", "hug", "stomp", "sleep", "tummy", "yes", "paws", "pose", "hairflip", "dreamy", "pounce", "beckon", "sway", "glance", "lean", "arch", "party", "fingerbite", "pout", "swirl", "twirl", "flaunt", "caress", "lure", "lounge", "kneel", "recline", "lookback", "hippop", "bend", "prone", "prowl", "shimmy", "purr", "bodyroll", "wiggle", "crawl"];
/// Предел своей модели: VRM с текстурами обычно 10–40 МБ.
pub const MAX_MODEL: usize = 80 * 1024 * 1024;
/// Предел файла движения.
pub const MAX_MOTION: usize = 16 * 1024 * 1024;
/// Больше движений не храним.
pub const MAX_MOTIONS: usize = 40;
/// Пределы полей персонажа.
pub const MAX_NAME: usize = 40;
pub const MAX_PERSONALITY: usize = 1500;
pub const MAX_SPEECH: usize = 600;
pub const MAX_MODEL_ID: usize = 200;
pub const TURN_OPEN: &str = desk_claude::injected::COMPANION_OPEN;
pub const TURN_CLOSE: &str = desk_claude::injected::COMPANION_CLOSE;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub enabled: bool,
    /// Имя загруженного файла своей модели (для показа); `None` — своей модели нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    /// Имя персонажа.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Характер.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub personality: String,
    /// Манера речи.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub speech: String,
    /// Выбранный наряд (`None` или нет такого — первая доступная модель).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outfit: Option<String>,
    /// Фон полноэкранного режима.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Движок, голос и скорость речи (`voice.rs`).
    #[serde(default, skip_serializing_if = "voice::VoiceSettings::is_default")]
    pub voice: voice::VoiceSettings,
    /// Инициатива: сама заговаривает по поводу (`initiative.rs`).
    #[serde(default, skip_serializing_if = "initiative::Initiative::is_default")]
    pub initiative: initiative::Initiative,
    /// Распознавание речи для разговора голосом (`stt.rs`).
    #[serde(default, skip_serializing_if = "stt::SttSettings::is_default")]
    pub stt: stt::SttSettings,
    /// Модель мини-чата (`chat.rs`); пусто — авто: дешёвая открытая из CLIProxy.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chat_model: String,
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("companion")
}

fn settings_file(data_dir: &Path) -> PathBuf {
    dir(data_dir).join("settings.json")
}

pub(crate) fn model_file(data_dir: &Path) -> PathBuf {
    dir(data_dir).join("custom.vrm")
}

fn motions_dir(data_dir: &Path) -> PathBuf {
    dir(data_dir).join("motions")
}

pub fn load(data_dir: &Path) -> Settings {
    std::fs::read(settings_file(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(data_dir: &Path, s: &Settings) -> std::io::Result<()> {
    crate::util::write_atomic(&settings_file(data_dir), serde_json::to_vec_pretty(s).unwrap_or_default())
}

/// Есть ли модель: своя `custom.vrm` или хотя бы один наряд `outfits/*.vrm`.
pub fn has_model(data_dir: &Path) -> bool {
    !wardrobe::outfit_names(data_dir).is_empty()
}

/// Компаньон действует: включён в настройках и есть модель.
pub fn enabled(data_dir: &Path) -> bool {
    load(data_dir).enabled && has_model(data_dir)
}

/// Действующий наряд: выбранный, если есть; иначе первая доступная модель; моделей нет — `None`.
pub fn outfit(data_dir: &Path, s: &Settings) -> Option<String> {
    wardrobe::current_outfit(data_dir, s.outfit.as_deref())
}

/// Текст отказа включить компаньон без модели.
pub const NO_MODEL: &str = "Модели компаньона нет: загрузите свою .vrm (Настройки → Вид → Компаньон), без неё компаньон выключен";

/// Имя движения из имени файла: строчные латинские буквы, цифры, `_` и `-` (остальное — `_`).
pub fn motion_name(raw: &str) -> Option<String> {
    let stem = raw.trim().trim_end_matches(".vrma").trim_end_matches(".VRMA");
    let mut out = String::new();
    for c in stem.chars() {
        let c = c.to_ascii_lowercase();
        out.push(if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' });
    }
    let out = out.trim_matches('_').to_string();
    // Пакет VRoid Project (VRMA_01…VRMA_07) — понятные имена для тегов.
    if let Some(n) = out.strip_prefix("vrma_0").and_then(|r| r.chars().next()) {
        let alias = match n {
            '1' => Some("show_body"),
            '2' => Some("greeting"),
            '3' => Some("peace"),
            '4' => Some("shoot"),
            '5' => Some("spin"),
            '6' => Some("model_pose"),
            '7' => Some("squat"),
            _ => None,
        };
        if let Some(a) = alias {
            return Some(a.into());
        }
    }
    (!out.is_empty() && out.len() <= 40 && out.chars().any(|c| c.is_ascii_alphanumeric())).then_some(out)
}

/// Загруженные движения (имена без `.vrma`, по алфавиту).
pub fn uploaded_motions(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(motions_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".vrma")).map(String::from))
        .filter(|n| motion_name(n).as_deref() == Some(n.as_str()))
        .collect();
    v.sort();
    v
}

/// Все движения для тегов: встроенные, потом загруженные (без повторов).
pub fn all_motions(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = BUILTIN_MOTIONS.iter().map(|s| s.to_string()).collect();
    for m in uploaded_motions(data_dir) {
        if !v.contains(&m) {
            v.push(m);
        }
    }
    v
}

/// Персонаж для промпта; пустые поля — пропускаются, всё пусто — пустая строка.
pub fn character_line(s: &Settings) -> String {
    let mut parts = Vec::new();
    if !s.name.trim().is_empty() {
        parts.push(format!("name: {}", s.name.trim()));
    }
    if !s.personality.trim().is_empty() {
        parts.push(format!("personality: {}", s.personality.trim()));
    }
    if !s.speech.trim().is_empty() {
        parts.push(format!("manner of speech: {}", s.speech.trim()));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!(
        "\nCompanion character (set by the owner): the avatar speaks as this character in its [say: …] lines — {}. It does not override the language rule, the panel markers or the project rules.",
        parts.join("; ")
    )
}

/// Голос аватара: реплики `[say: …]` отдельно от делового чата; `style` — стиль общения владельца
/// (`board/style.rs`): с компаньоном он относится только к репликам аватара.
pub fn voice_rule(style: &str) -> String {
    let mut s = String::from(
        "\nAvatar voice: what the avatar says aloud goes into [say: …] tags — one or two short spoken sentences, plain text without markdown or square brackets, the tag at the start of a paragraph or on its own line. The panel shows them in a bubble above the avatar and in the avatar's log, never in the chat. Keep the chat text itself businesslike: facts, results, plans and questions, without role-play, flirting or jokes; the character, mood and jokes live only in [say: …] lines. Add one or two [say: …] lines to every reply to the owner (not to tool arguments or messages to agents).",
    );
    let style = style.trim();
    if !style.is_empty() {
        s.push_str(&format!("\nAvatar voice style (set by the owner; applies only to [say: …] lines, not to the chat text): {style}"));
    }
    s
}

/// Правило про теги для системного промпта куратора.
pub fn prompt_rule(motions: &[String], outfits: &[String], backgrounds: &[String]) -> String {
    format!(
        "\nCompanion avatar: the owner's chat with you shows a 3D avatar that speaks for you. At the start of a paragraph of your reply to the owner you may put one emotion tag [{}] and/or one motion tag [motion:NAME] (NAME: {}). When the owner asks you to turn (turn around, show your back, stand sideways, face him) put [turn:DIR] (DIR: front, back, left, right or degrees -180..180, positive = towards your left); you hold that pose about 40 s and motions play at that angle. Some motions unlock only at a higher affection — the «{TURN_OPEN}» block at the start of each owner message lists what is open now; a locked one is refused. When the owner asks you to change clothes («переоденься») put [outfit:NAME] (NAME: {}); for the full-screen background — [bg:NAME] (NAME: {}). The panel hides the tags and plays them. Use them only when they fit the mood, not in every paragraph; never put them inside code, tool arguments, task descriptions or messages to agents.\nAffection: how you feel about the owner, 0–{}, shown as a heart. When the owner is friendly, thanks or praises you, end that reply with [affection:+N]; when the owner is rude or insulting — [affection:-N] (N 1–{}, one tag per reply); otherwise no tag. Let the current level colour your tone: colder at a low level, warmer and more playful at a high one.\nOwner memory: remember the owner's name and important facts they tell about themselves (preferences, plans, important dates, what matters to them) in your notes — update_state, section owner, one short fact per line «- …», dates as дд.мм (дд.мм.гггг for one-off events); drop outdated ones. The owner sees and edits this list in the panel («Что я о тебе помню»); what they deleted is forgotten — do not restore it. A few fitting facts come in the «{TURN_OPEN}» block; lean on them naturally in [say: …] lines (a question about a date, a preference). Do not keep another store.",
        EMOTIONS.join("|"),
        motions.join(", "),
        outfits.join(", "),
        backgrounds.join(", "),
        affection::MAX,
        affection::MAX_STEP,
    )
}

/// Абзац промпта куратора: компаньон выключен — пустая строка (промпт как без компаньона).
/// `style` — стиль общения владельца: с компаньоном он уходит в реплики аватара (чат деловой).
pub fn prompt_block(data_dir: &Path, style: &str) -> String {
    let s = load(data_dir);
    if !s.enabled || !has_model(data_dir) {
        return String::new();
    }
    format!(
        "{}{}{}",
        prompt_rule(&all_motions(data_dir), &wardrobe::outfit_names(data_dir), &wardrobe::background_names(data_dir)),
        voice_rule(style),
        character_line(&s),
    )
}

/// Блок в начало сообщения куратору: симпатия, что сейчас доступно и несколько уместных фактов о
/// хозяине (`facts` — из записок куратора, с пределом длины, `owner.rs`). Выключен — `None`.
pub fn turn_block(data_dir: &Path, facts: &[String]) -> Option<String> {
    let s = load(data_dir);
    if !s.enabled || !has_model(data_dir) {
        return None;
    }
    let a = affection::load(data_dir, Utc::now());
    let (open, locked): (Vec<String>, Vec<String>) = all_motions(data_dir).into_iter().partition(|m| affection::unlocked(m, a.level));
    let locked: Vec<String> = locked.iter().map(|m| format!("{m} ({})", affection::motion_level(m))).collect();
    let (tier, _) = affection::tier(a.level);
    let facts = owner::turn_line(facts, chrono::Local::now().date_naive()).map(|l| format!("\n{l}")).unwrap_or_default();
    Some(format!(
        "{TURN_OPEN}\nAffection {}/{} ({tier}). Motions: {}{}. Outfit: {} (have: {}). Background: {} (have: {}).{facts}\n{TURN_CLOSE}",
        a.level,
        affection::MAX,
        open.join(", "),
        if locked.is_empty() { String::new() } else { format!("; locked until level: {}", locked.join(", ")) },
        outfit(data_dir, &s).unwrap_or_default(),
        wardrobe::outfit_names(data_dir).join(", "),
        wardrobe::current_background(data_dir, s.background.as_deref()),
        wardrobe::background_names(data_dir).join(", "),
    ))
}

/// Наряд и фон из готового пункта ответа куратора; вернуть теги симпатии (их применит конец хода).
/// Компаньон выключен — ничего.
pub fn on_reply(desk: &Desk, text: &str) -> Vec<i32> {
    let dd = &desk.paths.data_dir;
    let tags = reply::parse(text);
    if tags.is_empty() || !enabled(dd) {
        return Vec::new();
    }
    let mut s = load(dd);
    let before = s.clone();
    if let Some(o) = tags.outfit.filter(|o| wardrobe::outfit_names(dd).contains(o)) {
        s.outfit = Some(o);
    }
    if let Some(b) = tags.background.filter(|b| wardrobe::background_names(dd).contains(b)) {
        s.background = Some(b);
    }
    if s != before {
        tracing::info!("компаньон: наряд {:?}, фон {:?} по ответу куратора", s.outfit, s.background);
        match save(dd, &s) {
            Ok(()) => desk.bus.emit(DeskEvent::CompanionChanged),
            Err(e) => tracing::warn!("компаньон: настройки не записаны: {e}"),
        }
    }
    tags.affection
}

/// Конец хода куратора: оценки симпатии за ответ (шаг ограничен).
pub fn on_turn_end(desk: &Desk, deltas: &[i32]) {
    let dd = &desk.paths.data_dir;
    if deltas.is_empty() || !enabled(dd) {
        return;
    }
    let mut real = 0;
    let a = affection::update(dd, Utc::now(), |a| real = a.apply_tags(deltas, Utc::now()));
    if real != 0 {
        tracing::info!("компаньон: симпатия {real:+} → {}", a.level);
        desk.bus.emit(DeskEvent::CompanionChanged);
    }
}

/// Владелец написал куратору: молчание кончилось.
pub fn on_owner(desk: &Desk) {
    let dd = &desk.paths.data_dir;
    if enabled(dd) {
        affection::update(dd, Utc::now(), |a| a.owner_spoke(Utc::now()));
    }
}

/// Файл похож на VRM/VRMA: бинарный glTF (`glTF`, версия 2).
pub fn is_glb(b: &[u8]) -> bool {
    b.len() >= 20 && &b[..4] == b"glTF" && u32::from_le_bytes([b[4], b[5], b[6], b[7]]) == 2
}

fn view(data_dir: &Path) -> Value {
    let s = load(data_dir);
    let size = std::fs::metadata(model_file(data_dir)).map(|m| m.len()).ok();
    let custom = match (&s.model_name, size) {
        (Some(name), Some(size)) => json!({ "name": name, "size": size }),
        (None, Some(size)) => json!({ "name": "custom.vrm", "size": size }),
        _ => Value::Null,
    };
    let a = affection::load(data_dir, Utc::now());
    let (tier, tier_label) = affection::tier(a.level);
    let motions = all_motions(data_dir);
    let levels: serde_json::Map<String, Value> = motions.iter().map(|m| (m.clone(), json!(affection::motion_level(m)))).collect();
    let history: Vec<&affection::Change> = a.history.iter().rev().take(8).collect();
    let has_model = has_model(data_dir);
    json!({
        "enabled": s.enabled && has_model,
        "hasModel": has_model,
        "customModel": custom,
        "emotions": EMOTIONS,
        "builtinMotions": BUILTIN_MOTIONS.as_slice(),
        "uploadedMotions": uploaded_motions(data_dir),
        "character": { "name": s.name, "personality": s.personality, "speech": s.speech },
        "affection": {
            "level": a.level,
            "max": affection::MAX,
            "step": affection::MAX_STEP,
            "tier": tier,
            "tierLabel": tier_label,
            "history": history,
        },
        "motionLevels": levels,
        "tiers": affection::TIERS.iter().map(|(from, k, l)| json!({ "from": from, "key": k, "label": l })).collect::<Vec<_>>(),
        "outfit": outfit(data_dir, &s),
        "outfits": wardrobe::outfits_view(data_dir, s.model_name.as_deref()),
        "background": wardrobe::current_background(data_dir, s.background.as_deref()),
        "backgrounds": wardrobe::backgrounds_view(data_dir),
        "voice": s.voice,
        "initiative": s.initiative,
        "stt": s.stt,
        "chatModel": s.chat_model,
    })
}

/// `GET /api/companion` — настройки, симпатия, наряды, фоны и движения.
async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(view(&desk.paths.data_dir))
}

#[derive(Deserialize)]
struct Patch {
    enabled: Option<bool>,
    name: Option<String>,
    personality: Option<String>,
    speech: Option<String>,
    outfit: Option<String>,
    background: Option<String>,
    affection: Option<i32>,
    initiative: Option<initiative::Patch>,
    #[serde(rename = "chatModel")]
    chat_model: Option<String>,
}

fn field(v: String, max: usize, what: &str) -> Result<String, ApiError> {
    let v = v.trim().to_string();
    if v.chars().count() > max {
        return Err(ApiError::new(400, format!("{what}: не длиннее {max} символов")));
    }
    Ok(v)
}

/// `POST /api/companion` — `{ enabled, name, personality, speech, outfit, background, affection, initiative, chatModel }`.
/// Персонаж и правило тегов попадут в промпт со следующего запуска куратора.
async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let p: Patch = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = &desk.paths.data_dir;
    let mut s = load(dd);
    if let Some(on) = p.enabled {
        if on && !has_model(dd) {
            return Err(ApiError::new(400, NO_MODEL));
        }
        s.enabled = on;
        tracing::info!("компаньон {}", if on { "включён" } else { "выключен" });
    }
    if let Some(v) = p.name {
        s.name = field(v, MAX_NAME, "Имя")?;
    }
    if let Some(v) = p.personality {
        s.personality = field(v, MAX_PERSONALITY, "Характер")?;
    }
    if let Some(v) = p.speech {
        s.speech = field(v, MAX_SPEECH, "Манера речи")?;
    }
    if let Some(o) = p.outfit {
        if !wardrobe::outfit_names(dd).contains(&o) {
            return Err(ApiError::new(400, format!("Наряда «{o}» нет")));
        }
        s.outfit = Some(o);
    }
    if let Some(b) = p.background {
        if !wardrobe::background_names(dd).contains(&b) {
            return Err(ApiError::new(400, format!("Фона «{b}» нет")));
        }
        s.background = Some(b);
    }
    if let Some(i) = &p.initiative {
        s.initiative = i.apply(&s.initiative).map_err(|e| ApiError::new(400, e))?;
    }
    if let Some(v) = p.chat_model {
        let v = field(v, MAX_MODEL_ID, "Модель мини-чата")?;
        if v.chars().any(char::is_whitespace) {
            return Err(ApiError::new(400, "Модель мини-чата: id без пробелов"));
        }
        s.chat_model = v;
    }
    save(dd, &s).map_err(|e| ApiError::new(500, format!("Настройки компаньона не записаны: {e}")))?;
    if let Some(level) = p.affection {
        affection::update(dd, Utc::now(), |a| a.set(level, Utc::now()));
    }
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

#[derive(Deserialize)]
struct Touch {
    zone: String,
}

/// `POST /api/companion/touch` — `{ zone }`: владелец коснулся аватара (клик или поглаживание).
/// Неуместная зона (`affection::rude_touch`: грудь, ягодицы, пах, бёдра до тёплой симпатии) отнимает
/// симпатию, остальные прибавляют — с лимитом
/// (`affection::Affection::touch`). Ответ — `{ delta, level }`; компаньон выключен — `delta: 0`.
async fn touch_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let t: Touch = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let Some(zone) = affection::touch_zone(&t.zone) else {
        return Err(ApiError::new(400, format!("Зоны «{}» нет", t.zone)));
    };
    let dd = &desk.paths.data_dir;
    if !enabled(dd) {
        return Ok(Json(json!({ "delta": 0, "level": affection::load(dd, Utc::now()).level })));
    }
    let mut real = 0;
    let a = affection::update(dd, Utc::now(), |a| real = a.touch(!affection::rude_touch(zone, a.level), Utc::now()));
    if real != 0 {
        tracing::info!("компаньон: касание «{zone}», симпатия {real:+} → {}", a.level);
        desk.bus.emit(DeskEvent::CompanionChanged);
    }
    Ok(Json(json!({ "delta": real, "level": a.level })))
}

#[derive(Deserialize)]
struct NameQuery {
    name: Option<String>,
}

fn glb_response(bytes: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "model/gltf-binary"), (header::CACHE_CONTROL, "no-cache")], bytes).into_response()
}

/// `GET /api/companion/model` — своя модель (нет — 404).
async fn model_get(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let b = std::fs::read(model_file(&desk.paths.data_dir)).map_err(|_| ApiError::new(404, "Своей модели нет"))?;
    Ok(glb_response(b))
}

/// `PUT /api/companion/model?name=…` — тело: файл `.vrm`; становится нарядом `custom`.
async fn model_put(State(desk): State<AppState>, Query(q): Query<NameQuery>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    if bytes.len() > MAX_MODEL {
        return Err(ApiError::new(413, format!("Модель больше {} МБ", MAX_MODEL / 1024 / 1024)));
    }
    if !is_glb(&bytes) {
        return Err(ApiError::new(400, "Это не VRM: нужен бинарный glTF 2.0 (.vrm)"));
    }
    let dd = &desk.paths.data_dir;
    write_atomic(&model_file(dd), &bytes).map_err(|e| ApiError::new(500, format!("Модель не записана: {e}")))?;
    let mut s = load(dd);
    s.model_name = Some(q.name.map(|n| n.chars().filter(|c| !c.is_control()).take(120).collect::<String>()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "custom.vrm".into()));
    s.outfit = Some(wardrobe::CUSTOM.into());
    save(dd, &s).map_err(|e| ApiError::new(500, e.to_string()))?;
    tracing::info!("компаньон: своя модель {} байт", bytes.len());
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

/// Удалили модель: выбранный наряд пропал — сбросить выбор; моделей не осталось — выключить.
fn after_model_removed(dd: &Path, mut s: Settings) -> Result<(), ApiError> {
    if s.outfit.as_ref().is_some_and(|o| !wardrobe::outfit_names(dd).contains(o)) {
        s.outfit = None;
    }
    if s.enabled && !has_model(dd) {
        s.enabled = false;
        tracing::info!("компаньон выключен: моделей не осталось");
    }
    save(dd, &s).map_err(|e| ApiError::new(500, e.to_string()))
}

/// `DELETE /api/companion/model` — убрать свою модель (последняя модель — компаньон выключается).
async fn model_delete(State(desk): State<AppState>) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let _ = std::fs::remove_file(model_file(dd));
    let mut s = load(dd);
    s.model_name = None;
    after_model_removed(dd, s)?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

/// Имя своего наряда из пути: не `custom` (так зовётся `custom.vrm`).
fn outfit_name(raw: &str) -> Result<String, ApiError> {
    own_name(raw, &[])
}

/// Имя своего фона из пути: не имя встроенного фона.
fn background_name(raw: &str) -> Result<String, ApiError> {
    own_name(raw, &wardrobe::BUILTIN_BACKGROUNDS)
}

fn own_name(raw: &str, builtin: &[&str]) -> Result<String, ApiError> {
    let name = wardrobe::item_name(raw).ok_or_else(|| ApiError::new(400, "Имя: латиница, цифры, - и _"))?;
    if builtin.contains(&name.as_str()) || name == wardrobe::CUSTOM {
        return Err(ApiError::new(400, format!("Имя «{name}» занято встроенным — выберите другое")));
    }
    Ok(name)
}

/// `GET /api/companion/outfits/:name` — модель наряда (`custom` — своя модель).
async fn outfit_get(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Response, ApiError> {
    let dd = &desk.paths.data_dir;
    let path = if name == wardrobe::CUSTOM { model_file(dd) } else { wardrobe::outfit_path(dd, &outfit_name(&name)?) };
    let b = std::fs::read(path).map_err(|_| ApiError::new(404, "Наряда нет"))?;
    Ok(glb_response(b))
}

/// `PUT /api/companion/outfits/:name` — тело: файл `.vrm`.
async fn outfit_put(State(desk): State<AppState>, UrlPath(name): UrlPath<String>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let name = outfit_name(&name)?;
    if bytes.len() > MAX_MODEL {
        return Err(ApiError::new(413, format!("Модель больше {} МБ", MAX_MODEL / 1024 / 1024)));
    }
    if !is_glb(&bytes) {
        return Err(ApiError::new(400, "Это не VRM: нужен бинарный glTF 2.0 (.vrm)"));
    }
    let have = wardrobe::uploaded_outfits(dd);
    if !have.iter().any(|(n, _)| *n == name) && have.len() >= wardrobe::MAX_OUTFITS {
        return Err(ApiError::new(400, format!("Нарядов уже {}: удалите лишние", wardrobe::MAX_OUTFITS)));
    }
    write_atomic(&wardrobe::outfit_path(dd, &name), &bytes).map_err(|e| ApiError::new(500, format!("Наряд не записан: {e}")))?;
    tracing::info!("компаньон: наряд {name}, {} байт", bytes.len());
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

async fn outfit_delete(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let name = outfit_name(&name)?;
    let _ = std::fs::remove_file(wardrobe::outfit_path(dd, &name));
    after_model_removed(dd, load(dd))?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

/// `GET /api/companion/backgrounds/:name` — картинка своего фона.
async fn background_get(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Response, ApiError> {
    let dd = &desk.paths.data_dir;
    let path = wardrobe::background_file(dd, &background_name(&name)?).ok_or_else(|| ApiError::new(404, "Фона нет"))?;
    let b = std::fs::read(&path).map_err(|_| ApiError::new(404, "Фона нет"))?;
    let mime = match wardrobe::image_ext(&b) {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => "image/jpeg",
    };
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], b).into_response())
}

/// `PUT /api/companion/backgrounds/:name` — тело: PNG, JPEG или WebP.
async fn background_put(State(desk): State<AppState>, UrlPath(name): UrlPath<String>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let name = background_name(&name)?;
    if bytes.len() > wardrobe::MAX_BACKGROUND {
        return Err(ApiError::new(413, format!("Картинка больше {} МБ", wardrobe::MAX_BACKGROUND / 1024 / 1024)));
    }
    let ext = wardrobe::image_ext(&bytes).ok_or_else(|| ApiError::new(400, "Фон: нужна картинка PNG, JPEG или WebP"))?;
    let have = wardrobe::uploaded_backgrounds(dd);
    if !have.iter().any(|(n, _)| *n == name) && have.len() >= wardrobe::MAX_BACKGROUNDS {
        return Err(ApiError::new(400, format!("Фонов уже {}: удалите лишние", wardrobe::MAX_BACKGROUNDS)));
    }
    wardrobe::remove_background(dd, &name);
    write_atomic(&wardrobe::backgrounds_dir(dd).join(format!("{name}.{ext}")), &bytes).map_err(|e| ApiError::new(500, format!("Фон не записан: {e}")))?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

async fn background_delete(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    wardrobe::remove_background(dd, &background_name(&name)?);
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

fn motion_path(data_dir: &Path, raw: &str) -> Result<(String, PathBuf), ApiError> {
    let name = motion_name(raw).ok_or_else(|| ApiError::new(400, "Имя движения: латиница, цифры, - и _"))?;
    let path = motions_dir(data_dir).join(format!("{name}.vrma"));
    Ok((name, path))
}

/// `GET /api/companion/motions/:name` — файл движения `.vrma`.
async fn motion_get(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Response, ApiError> {
    let (_, path) = motion_path(&desk.paths.data_dir, &name)?;
    let b = std::fs::read(path).map_err(|_| ApiError::new(404, "Движения нет"))?;
    Ok(glb_response(b))
}

/// `PUT /api/companion/motions/:name` — тело: файл `.vrma`.
async fn motion_put(State(desk): State<AppState>, UrlPath(name): UrlPath<String>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let (name, path) = motion_path(dd, &name)?;
    if bytes.len() > MAX_MOTION {
        return Err(ApiError::new(413, format!("Движение больше {} МБ", MAX_MOTION / 1024 / 1024)));
    }
    if !is_glb(&bytes) {
        return Err(ApiError::new(400, "Это не VRMA: нужен бинарный glTF 2.0 (.vrma)"));
    }
    let have = uploaded_motions(dd);
    if !have.contains(&name) && have.len() >= MAX_MOTIONS {
        return Err(ApiError::new(400, format!("Движений уже {MAX_MOTIONS}: удалите лишние")));
    }
    std::fs::create_dir_all(motions_dir(dd)).map_err(|e| ApiError::new(500, e.to_string()))?;
    std::fs::write(&path, &bytes).map_err(|e| ApiError::new(500, format!("Движение не записано: {e}")))?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

/// `DELETE /api/companion/motions/:name`.
async fn motion_delete(State(desk): State<AppState>, UrlPath(name): UrlPath<String>) -> Result<Json<Value>, ApiError> {
    let dd = &desk.paths.data_dir;
    let (_, path) = motion_path(dd, &name)?;
    let _ = std::fs::remove_file(path);
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(dd)))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/companion", get(route_get).post(route_post))
        .route("/api/companion/touch", post(touch_post))
        .route("/api/companion/touch/line", post(touch_line::route_post))
        .route("/api/companion/touch/lines", get(touch_line::route_lines))
        .route("/api/companion/model", get(model_get).put(model_put).delete(model_delete))
        .route("/api/companion/motions/{name}", put(motion_put).get(motion_get).delete(motion_delete))
        .route("/api/companion/outfits/{name}", put(outfit_put).get(outfit_get).delete(outfit_delete))
        .route("/api/companion/backgrounds/{name}", put(background_put).get(background_get).delete(background_delete))
        .route("/api/companion/voice", get(voice::route_get).post(voice::route_post))
        .route("/api/companion/voice/say", post(voice::route_say))
        .route("/api/companion/line", post(initiative::route_line))
        .route("/api/companion/chat", get(chat::route_get).post(chat::route_post).delete(chat::route_delete))
        .route("/api/companion/memory", get(owner::route_get).post(owner::route_post).delete(owner::route_delete))
        .route("/api/companion/voice/install", post(voice::route_install))
        .route("/api/companion/stt", get(stt::route_get).post(stt::route_post))
        .route("/api/companion/stt/recognize", post(stt::route_recognize))
        .route("/api/companion/stt/install", post(stt::route_install))
}

#[cfg(test)]
#[path = "companion_tests.rs"]
mod tests;
