use super::*;

// ---------- страница настроек ----------

/// Что знает сервер о сохранённых настройках: снимок хранилища, из которого собран конфиг на сейчас.
pub struct SettingsRuntime {
    loaded: Mutex<Option<String>>,
    /// Изменены общие ключи панели, которые действуют только после перезапуска ([`RESTART_APP_KEYS`]).
    pub(super) app_restart: std::sync::atomic::AtomicBool,
}

/// Чтение-правка-запись `projects.json` по одной: правки проектов и живых ключей не затирают друг друга.
/// Держать только вокруг синхронного кода (не через `.await`).
static STORE_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn store_lock() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

impl SettingsRuntime {
    pub fn new(data_dir: &Path) -> SettingsRuntime {
        SettingsRuntime { loaded: Mutex::new(std::fs::read_to_string(store_file(data_dir)).ok()), app_restart: Default::default() }
    }

    /// Хранилище поменялось мимо панели (руками в файле) — такие правки заработают после перезапуска.
    /// Правки со страницы настроек применяются сразу ([`apply`]) и сюда не попадают.
    pub(super) fn restart_needed(&self, data_dir: &Path) -> bool {
        let now = std::fs::read_to_string(store_file(data_dir)).ok();
        let loaded = self.loaded.lock().unwrap();
        let store = *loaded != now && without_live(loaded.as_deref()) != without_live(now.as_deref());
        store || self.app_restart.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Конфиг собран из хранилища в том виде, что сейчас на диске.
    fn mark_applied(&self, data_dir: &Path) {
        *self.loaded.lock().unwrap() = std::fs::read_to_string(store_file(data_dir)).ok();
    }
}

/// Применить сохранённое хранилище сразу: конфиг собирается заново (как при запуске) и подменяется,
/// службы проектов идут за ним ([`crate::desk::Desk::set_config`]), фронт получает `projects-changed`.
/// `cfg` — то, что вернул [`validate`] для только что сохранённого хранилища.
pub(crate) fn apply(desk: &crate::Desk, cfg: DeskConfig) {
    desk.settings.mark_applied(&desk.paths.data_dir);
    desk.set_config(cfg);
}

/// Хранилище без ключей, которые действуют на лету (разрешения, прогрев сборки): их правка не требует перезапуска.
pub(super) fn without_live(text: Option<&str>) -> Option<Value> {
    use crate::board::{
        budget, code_graph_desk, conventions, decisions, efficiency, mcp_pick, permit_library, protected, rules_review, schedule, selfproj,
        skill_inject, style, warm,
    };
    let project_keys: Vec<&str> = [
        permit_library::LIVE_PROJECT,
        schedule::LIVE_KEY,
        budget::LIVE_KEY,
        efficiency::LIVE_KEY,
        efficiency::OVERRIDES_KEY,
        decisions::LIVE_KEY,
        code_graph_desk::LIVE_KEY,
        protected::LIVE_KEY,
        selfproj::LIVE_KEY,
        style::LIVE_KEY,
        conventions::LIVE_KEY,
        conventions::STATE_KEY,
        rules_review::REVIEW_KEY,
    ]
    .into_iter()
    .chain(warm::LIVE_KEYS)
    .chain(mcp_pick::LIVE_KEYS)
    .chain(skill_inject::LIVE_KEYS)
    .chain(crate::ext::LIVE_KEYS.iter().copied())
    .collect();
    let mut v: Value = serde_json::from_str(text?).ok()?;
    if let Some(o) = v.as_object_mut() {
        o.remove(permit_library::LIVE_TOP);
        o.remove(style::LIVE_KEY);
    }
    for p in v["projects"].as_array_mut().into_iter().flatten() {
        if let Some(o) = p.as_object_mut() {
            for k in &project_keys {
                o.remove(*k);
            }
        }
    }
    Some(v)
}
