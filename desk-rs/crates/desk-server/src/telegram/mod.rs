//! Telegram: карточки «Ждут решения» приходят владельцу в бота, ответ — кнопками или текстом.
//!
//! Без входящего вебхука (панель за NAT): длинный опрос `getUpdates`, `offset` хранится на диске.
//! Бот один на панель (страница «Настройки» → Telegram): токен (только «задан / не задан», в
//! `DATA_DIR/telegram.json` с правами 0600, наружу и в журнал не уходит), привязка кодом
//! `/start <код>` — после неё принимаются нажатия и сообщения только этого `user_id` в этом `chat_id`.
//!
//! Сообщения сверяются с реестром [`crate::approvals::Approvals`] ([`Telegram::reconcile`]): по
//! событиям `approval-new` / `approval-resolved` и раз в [`TICK`]. Новая карточка — сообщение с
//! кнопками; изменилась (ответили на вопрос «Нужны решения», выбрали вариант) — правка;
//! решена где угодно — правка «✓ Разрешено (в панели)» без кнопок. Пачки — как в панели: карточка
//! «Нужны решения (N)» (`board::decisions`) — одно сообщение.
//!
//! Ответ идёт теми же функциями, что у панели: [`crate::approvals::decide_as`] и
//! [`crate::board::decisions::answer`], с `by: "telegram"`. В `callback_data` — короткий случайный
//! токен, а не id; он живёт, пока карточка открыта.
//!
//! Кураторы проектов пишут сюда сами (`send_telegram`, модуль `curator`): реплай владельца на такое
//! сообщение уходит куратору того проекта как сообщение из панели, ответ его хода — обратно реплаем.
//!
//! Новая версия панели ([`crate::update`]) — карточка «Новая версия S.L.V.S.» с «Обновить» / «Позже»,
//! одна на версию ([`Telegram::reconcile_update`]); `/update` — проверить и прислать её вручную.
//! «Обновить» — тот же [`crate::update::start`], что у кнопки панели. Карточка и ход обновления
//! хранятся в `telegram.json`: после перезапуска новая версия панели присылает «обновлено до …»
//! или ошибку с хвостом журнала.

mod admin;
pub mod api;
mod curator;
mod incoming;
mod noise;
pub mod render;
mod reconcile;
mod routes;
mod tasks;
#[cfg(test)]
mod tests;
mod update_card;

pub use routes::routes;
pub use tasks::spawn;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

use crate::app::{ApiError, AppState};
use crate::approvals::{ApprovalKind, Decision};
use crate::util::{read_json, write_json_private};
use crate::types::DeskEvent;
use crate::util::{iso_now, now_millis};
use crate::Desk;

use api::{Bot, BotError};
use render::{Act, DangerMode};

pub const FILE: &str = "telegram.json";
pub const DEFAULT_API: &str = "https://api.telegram.org";
/// Сверка с реестром без событий (ответы на вопросы «Нужны решения» в панели событий не шлют).
const TICK: Duration = Duration::from_secs(15);
/// Код привязки живёт 10 минут.
const PAIR_TTL_MS: i64 = 10 * 60 * 1000;

/// Виды карточек для переключателей. Вид, которого здесь нет (новый), включён по умолчанию.
pub const KINDS: &[(&str, &str)] = &[
    ("tool", "Разрешения инструментов"),
    ("digest", "«Нужны решения» (вопросы, защищённые пути, PR, влить без ворот)"),
    ("rule", "«Разрешать всегда?»"),
    ("budget", "Остановка по бюджету"),
    ("redmine", "Записи в Redmine (время, статус)"),
    ("report", "Отчёт за сутки"),
    ("question", "Вопросы агентов (ответ кнопками)"),
    ("plan", "Планы на одобрение (ответ — в панели)"),
    ("update", "Новые версии панели (кнопка «Обновить»)"),
];

/// Виды, выключенные, пока владелец не включит: «Нужны решения» и планы отвечают в панели.
pub const KINDS_OFF: &[&str] = &["digest", "plan"];

/// Слать ли вид `k`, если ключа в настройках нет.
pub fn kind_default(k: &str) -> bool {
    !KINDS_OFF.contains(&k)
}

/// Итога обновления не дождались за 6 ч (панель долго стояла) — больше не ждём.
const UPD_GIVE_UP_SECS: i64 = 6 * 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quiet {
    /// «23:00».
    pub from: String,
    /// «08:00».
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Вид карточки → слать ли; нет ключа — [`kind_default`].
    #[serde(default)]
    pub kinds: BTreeMap<String, bool>,
    /// Тихие часы: сообщения приходят без звука.
    #[serde(default)]
    pub quiet: Option<Quiet>,
    #[serde(default)]
    pub danger: DangerMode,
    /// Адрес панели для ссылки в сообщении (`https://…ts.net:4318`); пусто — без ссылки.
    #[serde(default)]
    pub panel_url: String,
    /// Новая карточка уходит, если не решена за столько минут (0 — сразу).
    #[serde(default = "default_delay")]
    pub delay_min: u32,
    /// Не слать карточки, пока владелец в панели (`noise`): уйдут, когда он уйдёт.
    #[serde(default = "yes")]
    pub hold_when_present: bool,
}

fn default_delay() -> u32 {
    3
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings { kinds: BTreeMap::new(), quiet: None, danger: DangerMode::default(), panel_url: String::new(), delay_min: default_delay(), hold_when_present: true }
    }
}

impl Settings {
    pub fn kind_on(&self, kind: ApprovalKind) -> bool {
        let k = serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        self.kinds.get(&k).copied().unwrap_or_else(|| kind_default(&k))
    }

    fn quiet_at(&self, hhmm: u32) -> bool {
        let parse = |s: &str| -> Option<u32> {
            let (h, m) = s.trim().split_once(':')?;
            let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        let Some(q) = &self.quiet else { return false };
        let (Some(from), Some(to)) = (parse(&q.from), parse(&q.to)) else { return false };
        if from <= to {
            (from..to).contains(&hhmm)
        } else {
            hhmm >= from || hhmm < to
        }
    }

    fn quiet_now(&self) -> bool {
        use chrono::Timelike;
        let now = chrono::Local::now();
        self.quiet_at(now.hour() * 60 + now.minute())
    }
}

/// Отправленное сообщение карточки.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    id: String,
    message_id: i64,
    /// Текст без кнопок (уже без секретов): к нему дописывается итог.
    text: String,
    hash: u64,
    /// Текст размечен HTML (`parse_mode`); старые сообщения — простой текст.
    #[serde(default)]
    html: bool,
}

/// Что с карточкой новой версии.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum UpdState {
    /// Ждёт «Обновить» / «Позже».
    Offered,
    /// «Позже»: на эту версию больше не пишем.
    Later,
    /// Обновление запущено (из Telegram или панели): ждём итог, в том числе после перезапуска.
    Applying,
    /// Не удалось: в карточке «Повторить».
    Failed,
    /// Обновлено, или итога не дождались, или есть версия новее.
    Closed,
}

/// Отправленная карточка новой версии (`telegram.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdCard {
    /// Версия: `latest:head` — как ключ «Позже» у плашки панели.
    key: String,
    message_id: i64,
    /// HTML карточки без строки итога.
    text: String,
    state: UpdState,
    /// Токен кнопок карточки: переживает перезапуск (кнопки старой карточки работают).
    token: String,
    /// Начало обновления (`runStarted`, секунды Unix): итог — только о нём.
    #[serde(default)]
    started: Option<i64>,
}

fn update_key(c: &crate::update::CheckResult) -> String {
    if c.head.is_empty() {
        c.latest.clone()
    } else {
        format!("{}:{}", c.latest, c.head)
    }
}

/// Сообщение «напишите ответ» ждёт ответа (reply) на:
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prompt {
    /// вопрос карточки «Нужны решения»;
    Decision(String),
    /// вопрос `.1` агента в карточке `.0` (`AskUserQuestion`).
    Ask(String, usize),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    chat_id: Option<i64>,
    #[serde(default)]
    user_id: Option<i64>,
    #[serde(default)]
    user_name: Option<String>,
    #[serde(default)]
    paired_at: Option<String>,
    #[serde(default)]
    offset: i64,
    #[serde(default)]
    settings: Settings,
    #[serde(default)]
    sent: Vec<Sent>,
    #[serde(default)]
    update: Option<UpdCard>,
    /// Сообщения кураторов (`send_telegram`, ответы на ходы из Telegram): `message_id` → проект,
    /// чтобы реплай владельца дошёл до нужного куратора и после перезапуска.
    #[serde(default)]
    outbox: Vec<curator::Out>,
    /// Отправки за последние сутки — для счётчиков в настройках.
    #[serde(default)]
    sends: Vec<noise::Mark>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    bot: Option<String>,
    connected: bool,
    last_error: Option<String>,
    /// Сколько нажатий и сообщений не от владельца пропущено.
    ignored: u64,
}

pub struct Telegram {
    file: PathBuf,
    st: Mutex<Stored>,
    base: Mutex<String>,
    http: reqwest::Client,
    /// Таймаут длинного опроса, с.
    poll_secs: AtomicU64,
    tick: Mutex<Duration>,
    pairing: Mutex<Option<(String, i64)>>,
    /// Токен кнопки → (карточка, действие).
    tokens: Mutex<HashMap<String, (String, Act)>>,
    /// Сообщение «напишите ответ» → чего оно ждёт.
    prompts: Mutex<HashMap<i64, Prompt>>,
    /// Ответы на вопросы агента, выбранные кнопками, пока не отправлены: карточка → ответы.
    picks: Mutex<HashMap<String, render::Picks>>,
    /// Смена токена: опрос и сверка начинают заново (или останавливаются).
    gen: watch::Sender<u64>,
    poke: Notify,
    status: Mutex<Status>,
    sync_lock: tokio::sync::Mutex<()>,
    /// Карточка новой версии: сверка и нажатия по очереди.
    update_lock: tokio::sync::Mutex<()>,
    /// Сообщения владельца из Telegram, переданные куратору: ответ его хода уйдёт реплаем.
    awaiting: Mutex<Vec<curator::Awaiting>>,
    /// Проекты, чей ход куратора начат сообщением из Telegram: его `send_telegram` уходит всегда.
    tg_turns: Mutex<HashSet<String>>,
    /// Последний пинг вкладки панели (мс Unix, 0 — не было).
    owner_active_at: AtomicI64,
}

fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn pair_code() -> String {
    const ABC: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut b);
    b.iter().map(|x| ABC[*x as usize % ABC.len()] as char).collect()
}

fn valid_token(t: &str) -> bool {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"^\d{3,15}:[A-Za-z0-9_\-]{20,80}$").unwrap());
    RE.is_match(t)
}

fn hash_of(r: &render::Rendered) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    r.text.hash(&mut h);
    for row in &r.rows {
        for (label, act) in row {
            label.hash(&mut h);
            act.hash(&mut h);
        }
        0u8.hash(&mut h);
    }
    h.finish()
}

/// Первые `n` символов (не байтов) — для коротких текстов в ответах на нажатия.
fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Клавиатура без кнопок: снять кнопки с закрытой карточки.
fn no_buttons() -> Value {
    json!({ "inline_keyboard": [] })
}

/// До трёх попыток с паузой `retry_after` (не дольше 30 с) на 429.
async fn retrying<T, F, Fut>(f: F) -> Result<T, BotError>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<T, BotError>>,
{
    let mut last = BotError::Retry(1);
    for _ in 0..3 {
        match f().await {
            Err(BotError::Retry(s)) => {
                last = BotError::Retry(s);
                tokio::time::sleep(Duration::from_secs(s.min(30))).await;
            }
            r => return r,
        }
    }
    Err(last)
}

impl Telegram {
    pub fn load(data_dir: &Path, env: &dyn crate::config::Env) -> Arc<Telegram> {
        let file = data_dir.join(FILE);
        let st: Stored = read_json(&file).unwrap_or_default();
        let base = env.var("DESK_TELEGRAM_API").filter(|s| !s.trim().is_empty()).unwrap_or_else(|| DEFAULT_API.to_string());
        Arc::new(Telegram {
            file,
            st: Mutex::new(st),
            base: Mutex::new(base),
            http: reqwest::Client::new(),
            poll_secs: AtomicU64::new(25),
            tick: Mutex::new(TICK),
            pairing: Mutex::new(None),
            tokens: Mutex::new(HashMap::new()),
            prompts: Mutex::new(HashMap::new()),
            picks: Mutex::new(HashMap::new()),
            gen: watch::channel(0).0,
            poke: Notify::new(),
            status: Mutex::new(Status::default()),
            sync_lock: tokio::sync::Mutex::new(()),
            update_lock: tokio::sync::Mutex::new(()),
            awaiting: Mutex::new(Vec::new()),
            tg_turns: Mutex::new(HashSet::new()),
            owner_active_at: AtomicI64::new(0),
        })
    }

    /// Другой адрес Bot API и короткий опрос (тесты с поддельным сервером).
    pub fn set_api(&self, base: &str, poll_secs: u64, tick: Duration) {
        *self.base.lock().unwrap() = base.to_string();
        self.poll_secs.store(poll_secs, Ordering::SeqCst);
        *self.tick.lock().unwrap() = tick;
        self.restart();
    }

    fn save(&self) {
        let st = self.st.lock().unwrap().clone();
        if let Err(e) = write_json_private(&self.file, &st) {
            tracing::warn!("{FILE}: {e}");
        }
    }

    fn restart(&self) {
        self.gen.send_modify(|g| *g += 1);
    }

    fn bot(&self) -> Option<Bot> {
        let token = self.st.lock().unwrap().token.clone()?;
        Some(Bot::new(self.http.clone(), &self.base.lock().unwrap(), &token))
    }

    /// Бот и чат владельца — только когда привязано.
    fn ready(&self) -> Option<(Bot, i64)> {
        let chat = self.st.lock().unwrap().chat_id?;
        Some((self.bot()?, chat))
    }

    fn token_secret(&self) -> Vec<String> {
        self.st.lock().unwrap().token.clone().into_iter().collect()
    }

    /// Ошибка в журнал и в статус — без токена и секретов.
    fn warn(&self, what: &str, e: &BotError) {
        let secrets = self.token_secret();
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let text = render::mask(&format!("{what}: {e}"), &known);
        tracing::warn!("telegram: {text}");
        let mut s = self.status.lock().unwrap();
        s.last_error = Some(text);
        if matches!(e, BotError::Network(_) | BotError::Unauthorized) {
            s.connected = false;
        }
    }

    fn ignore(&self) {
        // Чужой пользователь или чат: без подробностей (кто, что прислал).
        tracing::warn!("telegram: сообщение или нажатие не от привязанного владельца — пропущено");
        self.status.lock().unwrap().ignored += 1;
    }

    fn token_for(&self, card: &str, act: &Act) -> String {
        let mut t = self.tokens.lock().unwrap();
        if let Some((k, _)) = t.iter().find(|(_, (c, a))| c == card && a == act) {
            return k.clone();
        }
        let k = random_token(12);
        t.insert(k.clone(), (card.to_string(), act.clone()));
        k
    }

    fn forget(&self, card: &str) {
        self.tokens.lock().unwrap().retain(|_, (c, _)| c != card);
        self.picks.lock().unwrap().remove(card);
    }

    fn markup(&self, card: &str, rows: &[Vec<(String, Act)>]) -> Value {
        let rows: Vec<Value> = rows
            .iter()
            .map(|r| Value::Array(r.iter().map(|(label, act)| json!({ "text": label, "callback_data": self.token_for(card, act) })).collect()))
            .collect();
        json!({ "inline_keyboard": rows })
    }

    /// Кнопки карточки новой версии: `callback_data` из её токена (живёт и после перезапуска).
    fn update_markup(token: &str, rows: &[Vec<(String, Act)>]) -> Value {
        let data = |act: &Act| if *act == Act::Update { format!("upd:{token}") } else { format!("later:{token}") };
        let rows: Vec<Value> = rows.iter().map(|r| Value::Array(r.iter().map(|(label, act)| json!({ "text": label, "callback_data": data(act) })).collect())).collect();
        json!({ "inline_keyboard": rows })
    }

    fn set_update(&self, card: Option<UpdCard>) {
        self.st.lock().unwrap().update = card;
        self.save();
    }

    fn known(&self, desk: &Desk) -> Vec<String> {
        known_secrets(desk, &self.token_secret())
    }
}

/// Значения секретов панели (ключи проектов, токен бота) — скрыть, если попадут в текст.
fn known_secrets(desk: &Desk, extra: &[String]) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s.len() >= 6 => out.push(s.clone()),
            Value::Object(m) => m.values().for_each(|x| walk(x, out)),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = extra.to_vec();
    walk(&crate::project_store::read_secrets(&desk.paths.data_dir), &mut out);
    out
}
