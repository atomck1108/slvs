//! Симпатия компаньона к владельцу: 0–100, `DATA_DIR/companion/affection.json`.
//!
//! Растёт и падает по тегу модели `[affection:+N|-N]` в ответе куратора (шаг на ответ ограничен
//! [`MAX_STEP`]), падает от долгого молчания владельца ([`GRACE_DAYS`] без сообщений — потом
//! [`DECAY_PER_DAY`] в сутки; считается лениво при чтении), меняется от касаний аватара
//! ([`Affection::touch`]: не чаще [`TOUCH_GAP`] и не больше [`TOUCH_CAP`] за [`TOUCH_WINDOW`] —
//! спамом не накрутить). Уровень открывает движения
//! ([`MOTION_LEVELS`]) и меняет тон реакций ([`TIERS`]).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

pub const MAX: i32 = 100;
/// С чего начинаем знакомство.
pub const START: i32 = 30;
/// Больше за один ответ куратора уровень не меняется (сумма тегов обрезается).
pub const MAX_STEP: i32 = 5;
/// Дней без сообщений владельца, после которых симпатия начинает падать.
pub const GRACE_DAYS: i64 = 2;
pub const DECAY_PER_DAY: i32 = 3;
/// Окно лимита касаний.
pub const TOUCH_WINDOW: Duration = Duration::hours(6);
/// Больше за окно касания не прибавят (и не отнимут).
pub const TOUCH_CAP: i32 = 3;
/// Засчитанные касания одного знака — не чаще.
pub const TOUCH_GAP: Duration = Duration::minutes(2);
/// Сколько изменений помнить (для показа в настройках).
const HISTORY: usize = 20;

/// С какого уровня открывается встроенное движение (не в списке — с нуля, как загруженные `.vrma`).
pub const MOTION_LEVELS: [(&str, i32); 58] = [
    ("nod", 0),
    ("shake", 0),
    ("think", 0),
    ("sit", 0),
    ("clap", 0),
    ("shrug", 0),
    ("facepalm", 0),
    ("yawn", 0),
    ("point", 0),
    ("tummy", 0),
    ("yes", 0),
    ("paws", 10),
    ("pose", 20),
    ("hairflip", 20),
    ("dreamy", 30),
    ("pounce", 40),
    ("beckon", 50),
    ("sway", 50),
    ("glance", 50),
    ("lean", 60),
    ("arch", 60),
    ("party", 70),
    ("wave", 10),
    ("jump", 10),
    ("salute", 10),
    ("stomp", 10),
    ("peace", 20),
    ("sleep", 20),
    ("bow", 25),
    ("stretch", 25),
    ("spin", 30),
    ("cheer", 40),
    ("shy", 40),
    ("wink", 40),
    ("hug", 50),
    ("dance", 60),
    ("kiss", 60),
    ("heart", 80),
    // Соблазнительные позы (просьба владельца 05.12): самые смелые — с 95.
    ("fingerbite", 80),
    ("pout", 80),
    ("swirl", 80),
    ("twirl", 80),
    ("flaunt", 85),
    ("caress", 85),
    ("lure", 85),
    ("lounge", 85),
    ("kneel", 90),
    ("recline", 90),
    ("lookback", 90),
    ("hippop", 90),
    ("bend", 95),
    ("prone", 95),
    ("prowl", 95),
    ("shimmy", 95),
    ("purr", 100),
    ("bodyroll", 100),
    ("wiggle", 100),
    ("crawl", 100),
];

/// Ступени отношений: `(с уровня, ключ, подпись)`.
pub const TIERS: [(i32, &str, &str); 5] = [
    (0, "cold", "холодно"),
    (20, "acquainted", "знакомы"),
    (40, "friends", "друзья"),
    (60, "close", "близки"),
    (80, "adores", "обожает"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub at: DateTime<Utc>,
    pub delta: i32,
    pub level: i32,
    /// `tag` — оценка модели, `decay` — владелец давно не писал, `owner` — задано в настройках,
    /// `touch` — касание аватара.
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Affection {
    pub level: i32,
    /// Последнее сообщение владельца куратору (от него считается молчание).
    #[serde(default)]
    pub last_owner_at: Option<DateTime<Utc>>,
    /// До какого момента спад уже учтён.
    #[serde(default)]
    pub decayed_to: Option<DateTime<Utc>>,
    #[serde(default)]
    pub history: Vec<Change>,
    /// Учёт касаний для лимита.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touches: Option<Touches>,
}

/// Касания в текущем окне: сколько прибавили и отняли, когда засчитано последнее каждого знака.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Touches {
    pub since: DateTime<Utc>,
    pub up: i32,
    pub down: i32,
    #[serde(default)]
    pub last_up: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_down: Option<DateTime<Utc>>,
}

/// Зоны касания аватара (веб: `web/src/companion/touch.ts`). Спереди и сзади — по направлению тела.
/// Интимные: `chest`, `butt`, `thigh`, `private` (пах) — см. [`rude_touch`].
pub const TOUCH_ZONES: [&str; 16] = [
    "head", "face", "lips", "neck", "nape", "shoulder", "back", "arm", "hand", "chest", "belly", "lowerBack", "butt", "thigh", "leg", "private",
];

/// Зона из запроса: известная или прежняя `body` (весь перед корпуса, до разделения) — как `belly`.
pub fn touch_zone(name: &str) -> Option<&'static str> {
    let name = if name == "body" { "belly" } else { name };
    TOUCH_ZONES.iter().copied().find(|z| *z == name)
}

/// Неуместное касание (отнимает симпатию, как `rudeTouch` в `touch.ts`): грудь, ягодицы, пах —
/// всегда; бёдра — пока симпатия ниже тёплой (`touch_line::WARM`). На полной симпатии ([`MAX`])
/// неуместных касаний нет: они не отнимают симпатию.
pub fn rude_touch(zone: &str, level: i32) -> bool {
    if level >= MAX {
        return false;
    }
    match zone {
        "chest" | "butt" | "private" => true,
        "thigh" => level < super::touch_line::WARM,
        _ => false,
    }
}

impl Default for Affection {
    fn default() -> Self {
        Affection { level: START, last_owner_at: None, decayed_to: None, history: Vec::new(), touches: None }
    }
}

/// Уровень, с которого открыто движение.
pub fn motion_level(name: &str) -> i32 {
    MOTION_LEVELS.iter().find(|(n, _)| *n == name).map(|(_, l)| *l).unwrap_or(0)
}

pub fn unlocked(name: &str, level: i32) -> bool {
    level >= motion_level(name)
}

/// Ступень отношений: `(ключ, подпись)`.
pub fn tier(level: i32) -> (&'static str, &'static str) {
    TIERS.iter().rev().find(|(from, _, _)| level >= *from).map(|(_, k, l)| (*k, *l)).unwrap_or(("cold", "холодно"))
}

/// Шаг одного ответа: сумма тегов, обрезанная до ±[`MAX_STEP`].
pub fn step(deltas: &[i32]) -> i32 {
    deltas.iter().fold(0i32, |a, d| a.saturating_add(*d)).clamp(-MAX_STEP, MAX_STEP)
}

impl Affection {
    fn push(&mut self, delta: i32, why: &str, now: DateTime<Utc>) -> i32 {
        let before = self.level;
        self.level = (self.level + delta).clamp(0, MAX);
        let real = self.level - before;
        if real != 0 || why == "owner" {
            self.history.push(Change { at: now, delta: real, level: self.level, why: why.into() });
            let n = self.history.len();
            if n > HISTORY {
                self.history.drain(..n - HISTORY);
            }
        }
        real
    }

    /// Оценка модели за ответ (`deltas` — все теги ответа). Возвращает настоящее изменение.
    pub fn apply_tags(&mut self, deltas: &[i32], now: DateTime<Utc>) -> i32 {
        let d = step(deltas);
        if d == 0 { 0 } else { self.push(d, "tag", now) }
    }

    /// Владелец задал уровень в настройках.
    pub fn set(&mut self, level: i32, now: DateTime<Utc>) {
        let level = level.clamp(0, MAX);
        self.push(level - self.level, "owner", now);
    }

    /// Касание аватара: приятное (`+1`) или неуместное (`-1`). Засчитывается не чаще [`TOUCH_GAP`]
    /// для своего знака и не больше [`TOUCH_CAP`] за [`TOUCH_WINDOW`]. Возвращает настоящее изменение.
    pub fn touch(&mut self, pleasant: bool, now: DateTime<Utc>) -> i32 {
        let mut t = self.touches.take().filter(|t| now - t.since < TOUCH_WINDOW).unwrap_or(Touches { since: now, ..Default::default() });
        let (used, last) = if pleasant { (t.up, t.last_up) } else { (t.down, t.last_down) };
        // Часы перевели назад: «последнее» в будущем — тоже рано.
        let early = last.is_some_and(|l| now - l < TOUCH_GAP);
        let mut real = 0;
        if used < TOUCH_CAP && !early {
            real = self.push(if pleasant { 1 } else { -1 }, "touch", now);
            if pleasant {
                t.up += 1;
                t.last_up = Some(now);
            } else {
                t.down += 1;
                t.last_down = Some(now);
            }
        }
        self.touches = Some(t);
        real
    }

    /// Владелец написал: молчание кончилось.
    pub fn owner_spoke(&mut self, now: DateTime<Utc>) {
        self.last_owner_at = Some(now);
        self.decayed_to = None;
    }

    /// Спад за молчание до `now`: каждые полные сутки после [`GRACE_DAYS`] — минус [`DECAY_PER_DAY`].
    pub fn decay(&mut self, now: DateTime<Utc>) -> i32 {
        let Some(last) = self.last_owner_at else { return 0 };
        let from = self.decayed_to.unwrap_or(last + Duration::days(GRACE_DAYS));
        let days = (now - from).num_days();
        if days <= 0 {
            return 0;
        }
        self.decayed_to = Some(from + Duration::days(days));
        let d = i32::try_from(days).unwrap_or(i32::MAX / DECAY_PER_DAY).saturating_mul(DECAY_PER_DAY);
        self.push(-d, "decay", now)
    }
}

fn file(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("affection.json")
}

fn read(data_dir: &Path) -> Affection {
    std::fs::read(file(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(data_dir: &Path, a: &Affection) -> std::io::Result<()> {
    crate::util::write_atomic(&file(data_dir), serde_json::to_vec_pretty(a).unwrap_or_default())
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// Текущая симпатия (спад за молчание учтён и записан).
pub fn load(data_dir: &Path, now: DateTime<Utc>) -> Affection {
    update(data_dir, now, |_| ())
}

/// Изменить и записать (под замком: ответы разных кураторов не теряют шаги друг друга).
pub fn update<R>(data_dir: &Path, now: DateTime<Utc>, f: impl FnOnce(&mut Affection) -> R) -> Affection {
    let _g = lock();
    let mut a = read(data_dir);
    let before = a.clone();
    a.decay(now);
    f(&mut a);
    if a != before {
        if let Err(e) = save(data_dir, &a) {
            tracing::warn!("компаньон: симпатия не записана: {e}");
        }
    }
    a
}
