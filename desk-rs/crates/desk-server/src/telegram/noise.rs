//! Меньше шума: владелец в панели (пинг вкладки), задержка карточек, журнал и счётчики отправок.
//!
//! Панель шлёт `POST /api/telegram/presence`, пока вкладка на экране и владелец недавно что-то
//! делал (клавиатура, мышь, касание). Пинг не старше [`PRESENT_MS`] — владелец «в панели», с любого
//! устройства. Новая карточка уходит в Telegram, только когда она ждёт дольше задержки настроек
//! и владельца в панели нет ([`release`]); решённая за это время не уходит вовсе.

use super::*;

/// Владелец «в панели», если последний пинг не старше 3 минут.
pub const PRESENT_MS: i64 = 3 * 60 * 1000;
/// Счётчики отправок — за сутки.
const DAY_MS: i64 = 24 * 3600 * 1000;

/// Отметка отправки в Telegram (`telegram.json`): для счётчиков «за сутки».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Mark {
    /// мс Unix.
    pub(super) at: i64,
    /// `card`, `report`, `curator`, `reply`, `update`.
    pub(super) kind: String,
}

/// Пинг в `last` (мс, 0 — не было) — владелец в панели в момент `now`.
pub(super) fn present_at(last: i64, now: i64) -> bool {
    last > 0 && now - last < PRESENT_MS
}

/// Отправить ли новую карточку, созданную в `created` (мс), в момент `now`.
pub(super) fn release(created: i64, now: i64, s: &Settings, present: bool) -> bool {
    now - created >= i64::from(s.delay_min) * 60_000 && !(s.hold_when_present && present)
}

/// `created_at` карточки → мс; не разобрали — «давно» (не держать вечно).
pub(super) fn created_ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.timestamp_millis()).unwrap_or(0)
}

impl Telegram {
    /// Пинг вкладки панели: владелец здесь.
    pub fn owner_ping(&self) {
        self.owner_active_at.store(now_millis(), Ordering::SeqCst);
    }

    pub fn owner_present(&self) -> bool {
        present_at(self.owner_active_at.load(Ordering::SeqCst), now_millis())
    }

    /// Отправка ушла: строка в журнал и отметка для счётчиков.
    pub(super) fn note_send(&self, kind: &str, project: &str, silent: bool) {
        tracing::info!("telegram: отправлено kind={kind} project={project} silent={silent}");
        {
            let now = now_millis();
            let mut st = self.st.lock().unwrap();
            st.sends.retain(|m| now - m.at < DAY_MS);
            st.sends.push(Mark { at: now, kind: kind.to_string() });
        }
        self.save();
    }

    /// Сколько отправок за сутки по видам.
    pub(super) fn sent_day(&self) -> BTreeMap<String, u64> {
        let now = now_millis();
        let mut out = BTreeMap::new();
        for m in self.st.lock().unwrap().sends.iter().filter(|m| now - m.at < DAY_MS) {
            *out.entry(m.kind.clone()).or_insert(0) += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    #[test]
    fn presence_window() {
        assert!(!present_at(0, 10 * MIN), "пинга не было");
        assert!(present_at(10 * MIN, 12 * MIN));
        assert!(!present_at(10 * MIN, 13 * MIN), "3 минуты без пинга — ушёл");
    }

    #[test]
    fn hold_and_release() {
        let s = Settings::default();
        assert_eq!((s.delay_min, s.hold_when_present), (3, true));
        // Владельца нет: ждёт задержку, потом уходит.
        assert!(!release(0, 2 * MIN, &s, false));
        assert!(release(0, 3 * MIN, &s, false));
        // Владелец в панели — держим и после задержки, пока не уйдёт.
        assert!(!release(0, 30 * MIN, &s, true));
        // Переключатель выключен — только задержка; задержка 0 — сразу.
        let off = Settings { hold_when_present: false, delay_min: 0, ..Settings::default() };
        assert!(release(0, 0, &off, true));
        assert!(!release(0, 0, &Settings { delay_min: 0, ..Settings::default() }, true));
    }
}
