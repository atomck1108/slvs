//! Живая реплика на касание аватара: одна короткая фраза быстрой дешёвой моделью. Модель — как у
//! мини-чата (`chat::chat_models`: выбранная владельцем, иначе открытая из CLIProxy, маленькие первыми).
//! В промпте — персонаж и стиль голоса (как у живых реплик), симпатия, что за касание и последние
//! реплики мини-чата. Ответ ограничен по времени (`DEADLINE`): не успела — веб скажет локальную фразу
//! из `touchLines.ts`. Симпатию не меняет (это `POST /api/companion/touch`), историю мини-чата не пишет.
//!
//! Удачные фразы копятся в `touch_lines.json` (по ключу касания из `touchLines.ts`, симпатии и
//! «голосу» — отпечатку персонажа и стиля): `GET /api/companion/touch/lines` отдаёт их вебу, и тот
//! говорит их вместо заготовок, когда модель не спрашивает или не успела. Сменили персонажа или
//! стиль — старые фразы не отдаются (и со временем вытесняются).
//!
//! Запас — первым делом (задача #2f00b512): на касание decision-модуль (`crate::decide`, пока —
//! быстрая модель одним номером варианта) выбирает из фраз этого места, теплоты и голоса, кроме
//! [`RECENT`] недавно сказанных, подходящую к касанию, симпатии и настроению. Уверенно выбрал — она
//! и звучит (`from: "pool"`), за доли генерации; запас пуст, «ни одна не подходит» или уверенность
//! ниже [`PICK_THRESHOLD`] — фраза генерируется, как раньше (`from: "live"`). После касания место с
//! запасом меньше [`REFILL_TARGET`] пополняется в фоне одной новой фразой (одна генерация за раз, не
//! чаще [`REFILL_GAP`]); потолки файла — `KEEP_PER_SLOT` и `KEEP_TOTAL`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::Json;
use chrono::Utc;
use axum::extract::Query;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};

use super::chat::Line;
use crate::cliproxy::CliproxyTarget;
use crate::app::{ApiError, AppState};

/// Весь ответ (выбор модели и запросы) — не дольше: веб ждёт до 4 с.
pub const DEADLINE: Duration = Duration::from_millis(3500);
/// Меньше осталось — следующую модель не пробуем.
const MIN_TRY: Duration = Duration::from_millis(400);
/// Сколько последних реплик мини-чата дать модели и сколько символов от каждой.
pub const HISTORY: usize = 6;
const HISTORY_CHARS: usize = 200;
pub const GESTURES: [&str; 2] = ["tap", "stroke"];
/// `pleasant` — обычное касание, `rude` — неуместное (`affection::rude_touch`), `enough` — слишком часто подряд.
pub const KINDS: [&str; 3] = ["pleasant", "rude", "enough"];

/// С какой симпатии касания встречают тепло — как `TOUCH_WARM` в `touchLines.ts`.
pub const WARM: i32 = 40;
/// Сколько фраз хранить на один ключ касания, симпатию и голос.
pub const KEEP_PER_SLOT: usize = 30;
/// Сколько фраз хранить всего (старые голоса вытесняются).
pub const KEEP_TOTAL: usize = 600;

/// Сохранённая живая фраза.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Ключ касания, как `TouchLineKey` в `touchLines.ts`: `head.tap`, `private`, `enough`…
    pub key: String,
    /// Симпатия от `WARM` — тёплая фраза.
    pub warm: bool,
    /// Отпечаток персонажа и стиля голоса (`voice_print`).
    pub voice: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emotion: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    items: Vec<Saved>,
}

static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn saved_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    super::dir(data_dir).join("touch_lines.json")
}

/// Ключ касания для фраз — как `lineKey` в `touch.ts`.
pub fn line_key(zone: &str, gesture: &str, kind: &str) -> String {
    let zone = super::affection::touch_zone(zone).unwrap_or(zone);
    if kind == "enough" {
        "enough".into()
    } else if INTIMATE.contains(&zone) {
        zone.into()
    } else {
        format!("{zone}.{gesture}")
    }
}

/// Интимные зоны — одна фраза на клик и поглаживание (как `INTIMATE` в `touch.ts`).
pub const INTIMATE: [&str; 4] = ["chest", "butt", "thigh", "private"];

/// Ключ сохранённой фразы до разделения корпуса (`body.tap`) — нынешний (`belly.tap`).
fn current_key(key: &str) -> String {
    match key.strip_prefix("body.") {
        Some(g) => format!("belly.{g}"),
        None => key.to_string(),
    }
}

/// Отпечаток персонажа и стиля: сменились — сохранённые фразы не к месту.
pub fn voice_print(s: &super::Settings, style: &str) -> String {
    let h = Sha256::digest(system_prompt(s, style).as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Все сохранённые фразы (старые первыми).
pub fn load_saved(data_dir: &std::path::Path) -> Vec<Saved> {
    let items = std::fs::read_to_string(saved_file(data_dir)).ok().and_then(|t| serde_json::from_str::<Store>(&t).ok()).map(|s| s.items).unwrap_or_default();
    items.into_iter().map(|x| Saved { key: current_key(&x.key), ..x }).collect()
}

/// Запомнить фразу, если в том же месте нет почти такой же по смыслу (эмбеддинги BotHub,
/// [`crate::embed::SIMILAR`]); без них — только точный повтор не копится ([`remember`]).
/// `false` — фраза не добавлена как почти повтор.
pub async fn remember_new(desk: &crate::Desk, line: Saved) -> std::io::Result<bool> {
    let dd = &desk.paths.data_dir;
    if let Some(e) = crate::embed::get(desk).await {
        let saved = load_saved(dd);
        let slot: Vec<usize> = saved.iter().enumerate().filter(|(_, x)| x.key == line.key && x.warm == line.warm && x.voice == line.voice).map(|(i, _)| i).collect();
        if !slot.is_empty() {
            let mut texts: Vec<String> = saved.iter().map(|x| x.text.clone()).collect();
            texts.push(line.text.clone());
            let cache = super::dir(dd).join("touch_lines.vec.json");
            if let Some(v) = crate::embed::vectors(&*e, &cache, crate::embed::Kind::Same, &texts).await {
                let new = &v[v.len() - 1];
                if slot.iter().any(|i| crate::embed::cosine(&v[*i], new) >= crate::embed::SIMILAR) {
                    return Ok(false);
                }
            }
        }
    }
    remember(dd, line)?;
    Ok(true)
}

/// Запомнить фразу: такая же в том же месте уже есть — не дублировать; лишние — самые старые — убрать.
pub fn remember(data_dir: &std::path::Path, line: Saved) -> std::io::Result<()> {
    let _g = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut items = load_saved(data_dir);
    let same_slot = |a: &Saved, b: &Saved| a.key == b.key && a.warm == b.warm && a.voice == b.voice;
    if items.iter().any(|x| same_slot(x, &line) && x.text == line.text) {
        return Ok(());
    }
    items.push(line.clone());
    let in_slot = items.iter().filter(|x| same_slot(x, &line)).count();
    if in_slot > KEEP_PER_SLOT {
        let mut extra = in_slot - KEEP_PER_SLOT;
        items.retain(|x| {
            if extra > 0 && same_slot(x, &line) {
                extra -= 1;
                false
            } else {
                true
            }
        });
    }
    let from = items.len().saturating_sub(KEEP_TOTAL);
    let f = saved_file(data_dir);
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(f, serde_json::to_string_pretty(&Store { items: items[from..].to_vec() }).unwrap_or_default())
}

/// Что произошло — словами для модели.
pub fn touch_text(zone: &str, gesture: &str, kind: &str, level: i32, emotion: &str) -> String {
    let place = match super::affection::touch_zone(zone).unwrap_or(zone) {
        "head" => "the top of your head",
        "face" => "your cheek / face",
        "lips" => "your lips / mouth (almost like a kiss)",
        "neck" => "the front of your neck / under your chin",
        "nape" => "the back of your neck / nape (from behind)",
        "shoulder" => "your shoulder",
        "back" => "your back / shoulder blades (from behind)",
        "arm" => "your arm",
        "hand" => "your hand / palm (like holding hands)",
        "chest" => "your chest / breasts (an intimate place)",
        "belly" => "your belly / tummy",
        "lowerBack" => "your lower back (from behind)",
        "butt" => "your butt (from behind; an intimate place)",
        "thigh" => "your thigh (an intimate-ish place)",
        "leg" => "your knee / leg / feet",
        _ => "your crotch, between your legs (an inappropriate place)",
    };
    let how = if gesture == "stroke" { "is stroking" } else { "has just poked (tapped)" };
    let mut t = format!("The owner {how} {place} with the mouse or a finger.");
    match kind {
        "enough" => t.push_str(" They keep touching you over and over within a few seconds — it is too much now; tell them to stop or give you a break."),
        "rude" => t.push_str(" This is too forward; react to it."),
        _ => {}
    }
    t.push_str(&format!(" Your affection for the owner: {level} of {} (low — reserved, high — warm and playful).", super::affection::MAX));
    let e = emotion.trim();
    if !e.is_empty() {
        t.push_str(&format!(" Your face already shows: {e}."));
    }
    t
}

/// Системный промпт: реакция на касание, персонаж и стиль голоса владельца.
pub fn system_prompt(s: &super::Settings, style: &str) -> String {
    let mut p = format!(
        "You are the 3D companion avatar of the S.L.V.S. developer panel. The owner has just touched you on screen; react to the touch out loud right away. Reply with one short sentence in Russian (two at most, under 120 characters), plain text without markdown, quotes or square brackets. You may start with one emotion tag [{}]. Stay in character; you may lightly refer to the recent conversation. Do not invent facts about tasks and do not give the owner work.",
        super::EMOTIONS.join("|")
    );
    p.push_str(&super::initiative::persona(s, style));
    p
}

/// Сообщение модели: касание и, если есть, последние реплики мини-чата (коротко).
pub fn user_prompt(touch: &str, history: &[Line]) -> String {
    let from = history.len().saturating_sub(HISTORY);
    let recent: Vec<String> = history[from..]
        .iter()
        .map(|l| {
            let who = if l.role == "owner" { "Owner" } else { "You" };
            let text: String = l.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(HISTORY_CHARS).collect();
            format!("{who}: {text}")
        })
        .collect();
    if recent.is_empty() {
        touch.to_string()
    } else {
        format!("{touch}\n\nRecent conversation with the owner (oldest first):\n{}", recent.join("\n"))
    }
}

#[derive(Deserialize)]
struct TouchBody {
    #[serde(default)]
    project: String,
    zone: String,
    gesture: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    emotion: String,
}

/// `POST /api/companion/touch/line` — `{ project, zone, gesture, kind, emotion }` → `{ text, emotion, model }`.
/// Компаньон или живые реплики выключены — 409 без запроса к модели; модели нет или она не успела —
/// 503 (веб скажет локальную фразу).
pub async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let start = Instant::now();
    let b: TouchBody = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    if super::affection::touch_zone(&b.zone).is_none() {
        return Err(ApiError::new(400, format!("Зоны «{}» нет", b.zone)));
    }
    if !GESTURES.contains(&b.gesture.as_str()) {
        return Err(ApiError::new(400, format!("Жеста «{}» нет", b.gesture)));
    }
    let kind = if b.kind.is_empty() { "pleasant" } else { b.kind.as_str() };
    if !KINDS.contains(&kind) {
        return Err(ApiError::new(400, format!("Вида касания «{kind}» нет")));
    }
    let dd = desk.paths.data_dir.clone();
    let s = super::load(&dd);
    if !super::enabled(&dd) {
        return Err(ApiError::new(409, "Компаньон выключен"));
    }
    if !s.initiative.live {
        return Err(ApiError::new(409, "Живые реплики выключены"));
    }
    let emotion = if super::EMOTIONS.contains(&b.emotion.as_str()) { b.emotion.as_str() } else { "" };
    let pid = super::chat::project_of(&desk, &b.project);
    let (style, _) = crate::board::style::get(&desk, &pid);
    let level = super::affection::load(&dd, Utc::now()).level;
    let target = crate::cliproxy::cliproxy_target(&*desk.env).map_err(|e| ApiError::new(503, format!("Нет CLIProxy: {e}")))?;
    let models = super::chat::chat_models(&desk, &pid, &s.chat_model).await;
    if models.is_empty() {
        return Err(ApiError::new(503, "Нет модели для реплики"));
    }
    let system = system_prompt(&s, &style);
    let touch = touch_text(&b.zone, &b.gesture, kind, level, emotion);
    let user = user_prompt(&touch, &super::chat::load(&dd));
    let key = line_key(&b.zone, &b.gesture, kind);
    let warm = level >= WARM;
    let voice = voice_print(&s, &style);
    let slot = slot_id(&key, warm, &voice);
    let refill = Refill { key: key.clone(), warm, voice: voice.clone(), system: system.clone(), touch };

    // Сначала — фраза из запаса этого места (без недавно сказанных), если решатель в ней уверен.
    let pool = candidates(&load_saved(&dd), &key, warm, &voice, &recent(&dd, &slot));
    if !pool.is_empty() {
        let options: Vec<String> = pool.iter().map(|x| match &x.emotion {
            Some(e) => format!("[{e}] {}", x.text),
            None => x.text.clone(),
        }).collect();
        let q = crate::decide::Question::new(user.clone(), PICK_TASK, options).any_fits();
        let chain = crate::decide::chain(&desk, &models);
        let v = crate::decide::decide(&chain, &q, PICK_THRESHOLD, PICK_BUDGET).await;
        if let Some(line) = v.chosen().and_then(|i| pool.get(i)) {
            let by = v.pick.as_ref().map(|p| p.by.clone()).unwrap_or_default();
            said(&dd, &slot, &line.text);
            schedule_refill(&desk, &target, &models, refill);
            tracing::debug!("компаньон: фраза касания из запаса за {} мс", start.elapsed().as_millis());
            return Ok(Json(json!({ "text": line.text, "emotion": line.emotion, "model": by, "from": "pool" })));
        }
        let why = match &v.pick {
            Some(p) => format!("уверенность {:.2}{}", p.confidence, if p.choice.is_none() { ", ни одна не подходит" } else { "" }),
            None => v.errors.join("; "),
        };
        tracing::debug!("компаньон: из запаса ({}) не выбрано: {why}", pool.len());
    }

    // Запаса нет или выбор неуверенный — фраза генерируется, как раньше.
    match generate(&desk, &target, &models, &system, &user, DEADLINE.saturating_sub(start.elapsed())).await {
        Ok((text, emotion, m)) => {
            said(&dd, &slot, &text);
            save_line(&desk, Saved { key, warm, voice, text: text.clone(), emotion: emotion.clone() }).await;
            schedule_refill(&desk, &target, &models, refill);
            Ok(Json(json!({ "text": text, "emotion": emotion, "model": m, "from": "live" })))
        }
        Err(last) => {
            tracing::info!("компаньон: реплика на касание не получилась: {last}");
            Err(ApiError::new(503, format!("Модель не ответила: {last}")))
        }
    }
}

/// Задача решателю при выборе фразы из запаса.
pub const PICK_TASK: &str = "Choose the line the avatar should say out loud right now in reply to this touch. It must fit the place and kind of touch, the affection level and the current mood on the face, and not contradict the recent conversation. Answer 0 if none of the lines fits.";
/// Выбор из запаса — не дольше; остальное время до [`DEADLINE`] — генерации.
pub const PICK_BUDGET: Duration = Duration::from_millis(1200);
/// Уверенность выбора не ниже — фраза из запаса; ниже — генерация.
pub const PICK_THRESHOLD: f32 = 0.6;
/// Столько последних сказанных фраз места не предлагать снова (не повторяться подряд).
pub const RECENT: usize = 3;
/// Запас места пополняется в фоне до стольких фраз (дальше — только живыми ответами, до `KEEP_PER_SLOT`).
pub const REFILL_TARGET: usize = 8;
/// Фоновая генерация — не раньше чем через столько после касания (не мешать ответу)…
const REFILL_DELAY: Duration = Duration::from_secs(6);
/// …и не чаще одной на столько (одна за раз на всю панель).
const REFILL_GAP: Duration = Duration::from_secs(30);
/// Фоновой генерации не нужно спешить.
const REFILL_DEADLINE: Duration = Duration::from_secs(20);

/// Место запаса: ключ касания, теплота и голос.
pub fn slot_id(key: &str, warm: bool, voice: &str) -> String {
    format!("{key}|{}|{voice}", if warm { "warm" } else { "cool" })
}

/// Фразы места в запасе, кроме недавно сказанных (старые первыми). Фраз в месте мало — не
/// предлагаются только последние сказанные, чтобы хоть одна осталась (как `pick` в `touchLive.ts`);
/// самая последняя не предлагается никогда (одна фраза в месте — пусто, генерация).
pub fn candidates(saved: &[Saved], key: &str, warm: bool, voice: &str, recent: &[String]) -> Vec<Saved> {
    let slot: Vec<&Saved> = saved.iter().filter(|x| x.key == key && x.warm == warm && x.voice == voice).collect();
    let keep = recent.len().min(slot.len().saturating_sub(1).max(1));
    let avoid = &recent[recent.len() - keep..];
    slot.into_iter().filter(|x| !avoid.contains(&x.text)).cloned().collect()
}

type Said = HashMap<PathBuf, HashMap<String, VecDeque<String>>>;
static SAID: Lazy<Mutex<Said>> = Lazy::new(Default::default);

/// Фраза сказана в этом месте: следующие [`RECENT`] касаний её не повторят.
pub fn said(data_dir: &Path, slot: &str, text: &str) {
    let mut all = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let r = all.entry(data_dir.to_path_buf()).or_default().entry(slot.to_string()).or_default();
    r.retain(|t| t != text);
    r.push_back(text.to_string());
    while r.len() > RECENT {
        r.pop_front();
    }
}

/// Недавно сказанные в этом месте (старые первыми).
pub fn recent(data_dir: &Path, slot: &str) -> Vec<String> {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).get(data_dir).and_then(|m| m.get(slot)).map(|r| r.iter().cloned().collect()).unwrap_or_default()
}

/// Сгенерировать фразу: модели по очереди, всё — не дольше `deadline`. `(текст, эмоция, модель)`.
async fn generate(desk: &crate::Desk, target: &CliproxyTarget, models: &[String], system: &str, user: &str, deadline: Duration) -> Result<(String, Option<String>, String), String> {
    let start = Instant::now();
    let mut last = String::from("пустой ответ");
    for m in models {
        let left = deadline.saturating_sub(start.elapsed());
        if left < MIN_TRY {
            last = format!("не успела за {} мс", DEADLINE.as_millis());
            break;
        }
        let body = json!({
            "model": m,
            // 80 токенов обрывали фразу на ~40 знаках (кириллица дробится мелко); модель всё равно
            // останавливается сама на 1–2 предложениях, лишний запас время не тратит.
            "max_tokens": 240,
            "temperature": 1.0,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
        });
        match crate::model_router::ask_full(&desk.http, &target.base_url, &target.token, &body, left).await {
            Ok((text, cut)) => {
                // Оборванный ответ — до конца предложения; обрубок без него не звучит и не копится.
                let text = if cut { super::initiative::finish_cut(&text) } else { Some(text) };
                if text.is_none() {
                    last = "ответ оборван посреди фразы".into();
                }
                if let Some((text, emotion)) = text.as_deref().and_then(super::initiative::clean_line) {
                    return Ok((text, emotion, m.clone()));
                }
            }
            Err(e) => last = format!("{e:#}"),
        }
    }
    Err(last)
}

/// Сохранить фразу в запас. Проверка на почти повтор (эмбеддинги BotHub) — в фоне, ответ не
/// задерживает; без эмбеддингов — сразу.
async fn save_line(desk: &AppState, saved: Saved) {
    if crate::embed::get(desk).await.is_none() {
        if let Err(e) = remember(&desk.paths.data_dir, saved) {
            tracing::warn!("компаньон: фраза касания не сохранилась: {e}");
        }
    } else {
        let d = desk.clone();
        tokio::spawn(async move {
            if let Err(e) = remember_new(&d, saved).await {
                tracing::warn!("компаньон: фраза касания не сохранилась: {e}");
            }
        });
    }
}

/// Что нужно для фоновой фразы места.
#[derive(Debug, Clone)]
pub struct Refill {
    pub key: String,
    pub warm: bool,
    pub voice: String,
    pub system: String,
    /// Описание касания ([`touch_text`]).
    pub touch: String,
}

#[derive(Default)]
struct RefillState {
    busy: bool,
    last: Option<Instant>,
}

static REFILL: Lazy<Mutex<HashMap<PathBuf, RefillState>>> = Lazy::new(Default::default);

/// Начать фоновую генерацию: никакая не идёт и с прошлой прошло [`REFILL_GAP`]. `true` — начата,
/// конец — [`refill_done`].
pub fn refill_begin(data_dir: &Path) -> bool {
    let mut all = REFILL.lock().unwrap_or_else(|e| e.into_inner());
    let st = all.entry(data_dir.to_path_buf()).or_default();
    if st.busy || st.last.is_some_and(|t| t.elapsed() < REFILL_GAP) {
        return false;
    }
    st.busy = true;
    st.last = Some(Instant::now());
    true
}

pub fn refill_done(data_dir: &Path) {
    if let Some(st) = REFILL.lock().unwrap_or_else(|e| e.into_inner()).get_mut(data_dir) {
        st.busy = false;
    }
}

/// Снимает «идёт пополнение» и при отмене задачи.
struct RefillGuard(PathBuf);
impl Drop for RefillGuard {
    fn drop(&mut self) {
        refill_done(&self.0);
    }
}

/// Мало фраз в месте — через [`REFILL_DELAY`] в фоне дописать одну ([`refill_once`]).
fn schedule_refill(desk: &AppState, target: &CliproxyTarget, models: &[String], r: Refill) {
    let dd = desk.paths.data_dir.clone();
    if slot_len(&dd, &r) >= REFILL_TARGET || !refill_begin(&dd) {
        return;
    }
    let (desk, target, models) = (desk.clone(), target.clone(), models.to_vec());
    tokio::spawn(async move {
        let _g = RefillGuard(dd);
        tokio::time::sleep(REFILL_DELAY).await;
        refill_once(&desk, &target, &models, &r).await;
    });
}

fn slot_len(data_dir: &Path, r: &Refill) -> usize {
    load_saved(data_dir).iter().filter(|x| x.key == r.key && x.warm == r.warm && x.voice == r.voice).count()
}

/// Одна фоновая фраза места, непохожая на уже запасённые. Запас полон ([`REFILL_TARGET`]) — ничего не
/// делает. `true` — фраза добавлена.
pub async fn refill_once(desk: &AppState, target: &CliproxyTarget, models: &[String], r: &Refill) -> bool {
    let dd = &desk.paths.data_dir;
    let have: Vec<String> = load_saved(dd).into_iter().filter(|x| x.key == r.key && x.warm == r.warm && x.voice == r.voice).map(|x| x.text).collect();
    if have.len() >= REFILL_TARGET {
        return false;
    }
    let mut user = r.touch.clone();
    if !have.is_empty() {
        user.push_str("\n\nYou already have these lines for this touch; say something different:\n- ");
        user.push_str(&have.join("\n- "));
    }
    match generate(desk, target, models, &r.system, &user, REFILL_DEADLINE).await {
        Ok((text, emotion, _)) => {
            let line = Saved { key: r.key.clone(), warm: r.warm, voice: r.voice.clone(), text, emotion };
            match remember_new(desk, line).await {
                Ok(added) => added && slot_len(dd, r) > have.len(),
                Err(e) => {
                    tracing::warn!("компаньон: фоновая фраза касания не сохранилась: {e}");
                    false
                }
            }
        }
        Err(e) => {
            tracing::debug!("компаньон: фоновая фраза касания не получилась: {e}");
            false
        }
    }
}

#[derive(Deserialize)]
pub struct LinesQuery {
    #[serde(default)]
    project: String,
}

/// `GET /api/companion/touch/lines?project=` — `{ lines: [{ key, warm, text, emotion }] }`: сохранённые
/// живые фразы для нынешних персонажа и стиля голоса проекта (старые первыми).
pub async fn route_lines(State(desk): State<AppState>, Query(q): Query<LinesQuery>) -> Json<Value> {
    let dd = desk.paths.data_dir.clone();
    let s = super::load(&dd);
    let pid = super::chat::project_of(&desk, &q.project);
    let (style, _) = crate::board::style::get(&desk, &pid);
    let voice = voice_print(&s, &style);
    let lines: Vec<Value> = load_saved(&dd)
        .into_iter()
        .filter(|x| x.voice == voice)
        .map(|x| json!({ "key": x.key, "warm": x.warm, "text": x.text, "emotion": x.emotion }))
        .collect();
    Json(json!({ "lines": lines }))
}
