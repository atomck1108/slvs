//! Инициатива компаньона: аватар сам заговаривает по поводу (тишина, время суток, доска, возвращение
//! владельца). Поводы, лимиты и локальные фразы — в вебе (`web/src/companion/initiative.ts`); здесь —
//! настройки (общие для устройств) и «живая реплика»: одна короткая фраза дешёвой моделью через
//! CLIProxy со стилем голоса аватара из настроек (стиль куратора проекта и персонаж). Куратора не
//! трогает: ни сессии, ни ленты, ни хода.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::Json;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

/// Пределы интервалов, мин (дробные — для стенда с укороченными интервалами).
pub const MIN_MINUTES: f64 = 0.05;
pub const MAX_MINUTES: f64 = 24.0 * 60.0;
/// Длиннее подробность повода не берём (название задачи и т. п.).
const MAX_DETAIL: usize = 400;
/// Длиннее реплику не показываем.
const MAX_LINE: usize = 200;
/// Поводы, которые понимает живая реплика.
pub const OCCASIONS: [&str; 7] = ["silence", "greeting", "work", "done", "failed", "return", "remember"];

/// Настройки инициативы (`settings.json` компаньона, ключ `initiative`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Initiative {
    /// Выключатель «Инициатива» в «Вид».
    pub enabled: bool,
    /// Живые реплики (дешёвая модель); выключено — только локальные фразы, без запросов.
    pub live: bool,
    /// Не чаще одной реплики за столько минут.
    pub gap_minutes: f64,
    /// Тишина: владелец не пишет столько минут при открытом окне.
    pub silence_minutes: f64,
    /// Агент работает дольше стольких минут.
    pub work_minutes: f64,
    /// Владелец вернулся после отсутствия не короче стольких минут.
    pub away_minutes: f64,
    /// Ночью молчит.
    pub quiet_night: bool,
    /// Ночь: с какого часа и до какого (0–23, местное время браузера).
    pub night_from: u8,
    pub night_to: u8,
}

impl Default for Initiative {
    fn default() -> Self {
        Initiative { enabled: true, live: false, gap_minutes: 20.0, silence_minutes: 30.0, work_minutes: 25.0, away_minutes: 15.0, quiet_night: true, night_from: 23, night_to: 8 }
    }
}

impl Initiative {
    pub fn is_default(&self) -> bool {
        *self == Initiative::default()
    }
}

/// Правка из `POST /api/companion` (`initiative: { … }`): только заданные поля.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub enabled: Option<bool>,
    pub live: Option<bool>,
    pub gap_minutes: Option<f64>,
    pub silence_minutes: Option<f64>,
    pub work_minutes: Option<f64>,
    pub away_minutes: Option<f64>,
    pub quiet_night: Option<bool>,
    pub night_from: Option<u8>,
    pub night_to: Option<u8>,
}

fn minutes(v: f64, what: &str) -> Result<f64, String> {
    if !v.is_finite() || !(MIN_MINUTES..=MAX_MINUTES).contains(&v) {
        return Err(format!("{what}: от {MIN_MINUTES} до {MAX_MINUTES} мин"));
    }
    Ok(v)
}

fn hour(v: u8, what: &str) -> Result<u8, String> {
    if v > 23 {
        return Err(format!("{what}: час 0–23"));
    }
    Ok(v)
}

impl Patch {
    /// Применить к `i`; ошибка — текстом причины (ничего не меняется).
    pub fn apply(&self, i: &Initiative) -> Result<Initiative, String> {
        let mut n = i.clone();
        if let Some(v) = self.enabled {
            n.enabled = v;
        }
        if let Some(v) = self.live {
            n.live = v;
        }
        if let Some(v) = self.gap_minutes {
            n.gap_minutes = minutes(v, "Пауза между репликами")?;
        }
        if let Some(v) = self.silence_minutes {
            n.silence_minutes = minutes(v, "Тишина")?;
        }
        if let Some(v) = self.work_minutes {
            n.work_minutes = minutes(v, "Долгая работа агента")?;
        }
        if let Some(v) = self.away_minutes {
            n.away_minutes = minutes(v, "Отсутствие")?;
        }
        if let Some(v) = self.quiet_night {
            n.quiet_night = v;
        }
        if let Some(v) = self.night_from {
            n.night_from = hour(v, "Начало ночи")?;
        }
        if let Some(v) = self.night_to {
            n.night_to = hour(v, "Конец ночи")?;
        }
        Ok(n)
    }
}

/// Что за повод — словами для модели.
fn occasion_text(occasion: &str, detail: &str) -> String {
    let d = detail.trim();
    let base = match occasion {
        "silence" => "The owner has been quiet for a while; the panel is open in front of them.",
        "greeting" => "The owner has just opened the panel. Greet them for the time of day.",
        "work" => "An agent has been working on a task for a long time.",
        "done" => "A task has just been finished and merged.",
        "failed" => "An agent's task has just failed (an error or failed checks).",
        "return" => "The owner has come back to the panel after being away.",
        "remember" => "You recall something the owner told you earlier (in Details, from your notes about them). Bring it up warmly and briefly: ask how it went if it already happened, mention the date if it is soon, or just show you remember. Do not add facts of your own.",
        _ => "Say something small and friendly.",
    };
    if d.is_empty() {
        base.to_string()
    } else {
        format!("{base} Details: {d}")
    }
}

/// Персонаж простыми словами (имя, характер, манера речи); пусто — не задан.
fn character(s: &super::Settings) -> String {
    let mut parts = Vec::new();
    for (k, v) in [("name", &s.name), ("personality", &s.personality), ("manner of speech", &s.speech)] {
        if !v.trim().is_empty() {
            parts.push(format!("{k}: {}", v.trim()));
        }
    }
    parts.join("; ")
}

/// Системный промпт живой реплики: стиль и персонаж — из настроек владельца.
pub fn system_prompt(s: &super::Settings, style: &str) -> String {
    let mut p = format!(
        "You write one spontaneous spoken line for the 3D companion avatar of the S.L.V.S. developer panel: the avatar speaks up on its own, nobody asked it. Reply with one or two short sentences in Russian, at most {MAX_LINE} characters, plain text without markdown, quotes or square brackets. You may start with one emotion tag [{}]. Do not invent facts about tasks, do not give the owner work, do not ask to reply.",
        super::EMOTIONS.join("|")
    );
    p.push_str(&persona(s, style));
    p
}

/// Персонаж и стиль голоса строками для системного промпта (пусто — не заданы). Общие у живых реплик
/// инициативы и касаний (`touch_line.rs`).
pub(super) fn persona(s: &super::Settings, style: &str) -> String {
    let mut p = String::new();
    let c = character(s);
    if !c.is_empty() {
        p.push_str(&format!("\nCompanion character (set by the owner): {c}."));
    }
    let style = style.trim();
    if !style.is_empty() {
        p.push_str(&format!("\nAvatar voice style (set by the owner): {style}"));
    }
    p
}

static EMOTION_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\[(neutral|happy|angry|sad|relaxed|surprised)\]\s*").expect("regex"));
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]").expect("regex"));

/// Ответ модели → реплика и эмоция: без тегов, кавычек и Markdown, одной строкой, до `MAX_LINE`.
pub fn clean_line(text: &str) -> Option<(String, Option<String>)> {
    let t = text.trim();
    let emotion = EMOTION_HEAD.captures(t).map(|c| c[1].to_lowercase());
    let t = EMOTION_HEAD.replace(t, "");
    let t = BRACKETS.replace_all(&t, "");
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_matches(|c: char| matches!(c, '"' | '\'' | '«' | '»' | '“' | '”' | '*' | '_' | '`' | '#' | ' '));
    if t.is_empty() {
        return None;
    }
    let mut out: String = t.chars().take(MAX_LINE).collect();
    if t.chars().count() > MAX_LINE {
        out = out.trim_end().to_string() + "…";
    }
    Some((out, emotion))
}

/// Ответ, оборванный по `max_tokens`, — до конца последнего предложения (`.!?…`). Без конца
/// предложения — `None`: обрубок посреди слова не звучит и не копится.
pub fn finish_cut(text: &str) -> Option<String> {
    let end = text.rfind(['.', '!', '?', '…'])?;
    let t = text[..end + text[end..].chars().next()?.len_utf8()].trim();
    // Тег эмоции и пара букв — не фраза.
    (EMOTION_HEAD.replace(t, "").trim().chars().count() >= 8).then(|| t.to_string())
}

/// Дешёвые модели: `board.memory.summarizer`, иначе модели маршрутизатора, иначе цепочка куратора.
pub(super) async fn cheap_models(desk: &Arc<Desk>, pid: &str) -> Vec<String> {
    let mut models = desk.config().board.memory.summarizer.clone();
    if models.is_empty() {
        models = desk.config().router.models.clone();
    }
    if models.is_empty() {
        let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
        models = desk.failover.usable(&*env, pid, crate::failover::Role::Curator).await;
    }
    models.into_iter().filter(|m| !m.trim().is_empty()).take(2).collect()
}

#[derive(Deserialize)]
struct LineBody {
    project: String,
    occasion: String,
    #[serde(default)]
    detail: String,
}

/// `POST /api/companion/line` — `{ project, occasion, detail }` → `{ text, emotion }`: живая реплика.
/// Компаньон, инициатива или живые реплики выключены — 409 без запроса к модели; модели нет или она
/// не ответила — 503 (веб скажет локальную фразу).
pub async fn route_line(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let b: LineBody = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = &desk.paths.data_dir;
    let s = super::load(dd);
    if !super::enabled(dd) {
        return Err(ApiError::new(409, "Компаньон выключен"));
    }
    if !s.initiative.enabled || !s.initiative.live {
        return Err(ApiError::new(409, "Живые реплики выключены"));
    }
    if !OCCASIONS.contains(&b.occasion.as_str()) {
        return Err(ApiError::new(400, format!("Нет повода «{}»", b.occasion)));
    }
    let detail: String = b.detail.chars().take(MAX_DETAIL).collect();
    let (style, _) = crate::board::style::get(&desk, &b.project);
    let target = crate::cliproxy::cliproxy_target(&*desk.env).map_err(|e| ApiError::new(503, format!("Нет CLIProxy: {e}")))?;
    let models = cheap_models(&desk, &b.project).await;
    if models.is_empty() {
        return Err(ApiError::new(503, "Нет дешёвой модели"));
    }
    let system = system_prompt(&s, &style);
    let user = occasion_text(&b.occasion, &detail);
    let mut last = String::from("пустой ответ");
    for m in &models {
        let body = json!({
            "model": m,
            // По-русски токен — 2–4 знака: 200 знаков реплики с тегом эмоции влезают с запасом.
            "max_tokens": 400,
            "temperature": 0.9,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
        });
        match crate::model_router::ask_full(&desk.http, &target.base_url, &target.token, &body, Duration::from_secs(12)).await {
            Ok((text, cut)) => {
                let text = if cut { finish_cut(&text) } else { Some(text) };
                if let Some((text, emotion)) = text.as_deref().and_then(clean_line) {
                    return Ok(Json(json!({ "text": text, "emotion": emotion, "model": m })));
                }
            }
            Err(e) => last = format!("{e:#}"),
        }
    }
    tracing::info!("компаньон: живая реплика не получилась: {last}");
    Err(ApiError::new(503, format!("Модель не ответила: {last}")))
}
