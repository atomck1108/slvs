//! Место на диске: потолок кэша сборок панели (`board/warm/`), ротация журналов (`daylog.rs`) и
//! проверка свободного места.
//!
//! Настройки — `DATA_DIR/disk.json` (читаются на лету): `buildCacheMaxGb` (6) — весь кэш сборок панели
//! (`DATA_DIR/cache`), `logKeepDays` (14) и `logMaxMb` (300) — журналы `DATA_DIR/logs`, `minFreeGb` (3) —
//! ниже этого свободного места панель предупреждает владельца и сама чистит кэш и журналы.
//! Фоновая проверка — раз в 10 минут ([`spawn`]); перед прогревом worktree — [`before_warm`].
//! Кэши yarn/uv и `target` репозиториев панель только меряет и подсказывает команду — не удаляет.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::app::{ApiError, AppState};
use crate::board::warm::{self, CacheKeep, CapReport};
use crate::daylog::{self, LogReport};
use crate::i18n::Lang;
use crate::types::{DeskEvent, PushMessage};

const GB: f64 = (1u64 << 30) as f64;
/// Как часто фон проверяет место.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// Повторное предупреждение о нехватке места — не чаще.
const RENOTIFY: Duration = Duration::from_secs(6 * 3600);
/// Размер внешних кэшей меряется долго (сотни тысяч файлов) — не чаще.
const EXTERNAL_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiskSettings {
    pub build_cache_max_gb: f64,
    pub log_keep_days: u64,
    pub log_max_mb: u64,
    pub min_free_gb: f64,
}

impl Default for DiskSettings {
    fn default() -> Self {
        DiskSettings { build_cache_max_gb: 6.0, log_keep_days: 14, log_max_mb: 300, min_free_gb: 3.0 }
    }
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("disk.json")
}

impl DiskSettings {
    pub fn load(data_dir: &Path) -> DiskSettings {
        std::fs::read_to_string(file(data_dir)).ok().and_then(|t| serde_json::from_str::<DiskSettings>(&t).ok()).unwrap_or_default().sanitized()
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        crate::util::write_json_private(&file(data_dir), &self.clone().sanitized())
    }

    /// Значения в разумных пределах: битое число не должно ни стереть всё, ни отключить ротацию.
    pub fn sanitized(self) -> DiskSettings {
        let d = DiskSettings::default();
        let num = |v: f64, lo: f64, hi: f64, def: f64| if v.is_finite() { v.clamp(lo, hi) } else { def };
        DiskSettings {
            build_cache_max_gb: num(self.build_cache_max_gb, 0.0, 10_000.0, d.build_cache_max_gb),
            log_keep_days: self.log_keep_days.clamp(1, 3650),
            log_max_mb: self.log_max_mb.clamp(10, 1_000_000),
            min_free_gb: num(self.min_free_gb, 0.0, 10_000.0, d.min_free_gb),
        }
    }

    pub fn cache_max_bytes(&self) -> u64 {
        (self.build_cache_max_gb * GB) as u64
    }

    pub fn log_keep(&self) -> Duration {
        Duration::from_secs(self.log_keep_days * 24 * 3600)
    }

    pub fn log_max_bytes(&self) -> u64 {
        self.log_max_mb << 20
    }

    pub fn min_free_bytes(&self) -> u64 {
        (self.min_free_gb * GB) as u64
    }
}

/// Свободное место на разделе с `path` (Windows: `GetDiskFreeSpaceExW`).
#[cfg(windows)]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: строка с нулём на конце живёт до конца вызова, необязательные указатели — null.
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Свободное место на разделе с `path` (`df`: без libc в зависимостях).
#[cfg(not(windows))]
pub fn free_space(path: &Path) -> Option<u64> {
    let out = desk_claude::command::std_command("df").args(["-B1", "--output=avail"]).arg(path).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).lines().last()?.trim().parse().ok()
}

// ---------- чистка ----------

/// Итог чистки: кэш сборок и журналы.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanReport {
    pub at: String,
    /// `manual` — «Очистить сейчас», `low` — мало места, `cap` — плановая (потолки).
    pub reason: String,
    pub cache: CapReport,
    pub logs: LogReport,
    pub freed: u64,
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Кэш — не больше `cache_max`, журналы — по настройкам. Без `Desk`: для фона и тестов.
pub fn clean_dirs(data_dir: &Path, keep: &CacheKeep, s: &DiskSettings, cache_max: u64, reason: &str) -> CleanReport {
    let cache = warm::enforce_cache_cap(&data_dir.join("cache"), None, cache_max, keep);
    let logs = daylog::rotate(&daylog::logs_dir(data_dir), s.log_keep(), s.log_max_bytes(), &today());
    let freed = cache.freed() + logs.before.saturating_sub(logs.after);
    CleanReport { at: chrono::Local::now().to_rfc3339(), reason: reason.into(), cache, logs, freed }
}

/// Итог проверки места.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckOutcome {
    /// Свободно до проверки (`None` — `df` не ответил).
    pub free_before: Option<u64>,
    pub free_after: Option<u64>,
    /// Места было меньше порога — кэш вычищен до активных копий и баз.
    pub low: bool,
    pub report: CleanReport,
}

/// Плановая чистка (потолки), а при свободном месте меньше `minFreeGb` — вся, что можно.
pub fn check_dirs(data_dir: &Path, keep: &CacheKeep, s: &DiskSettings, free: impl Fn() -> Option<u64>) -> CheckOutcome {
    let free_before = free();
    let low = free_before.is_some_and(|f| f < s.min_free_bytes());
    let (max, reason) = if low { (0, "low") } else { (s.cache_max_bytes(), "cap") };
    let report = clean_dirs(data_dir, keep, s, max, reason);
    let free_after = if report.freed > 0 { free() } else { free_before };
    CheckOutcome { free_before, free_after, low, report }
}

// ---------- состояние ----------

#[derive(Default)]
struct DiskState {
    /// Свободного места меньше порога (по последнему замеру после чистки).
    low: bool,
    /// Когда последний раз предупреждали владельца.
    notified: Option<Instant>,
    last_clean: Option<CleanReport>,
    external: Option<(Instant, Vec<External>)>,
}

fn state() -> &'static Mutex<DiskState> {
    static S: std::sync::OnceLock<Mutex<DiskState>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// Проверка с последствиями: состояние, событие во фронт, push при нехватке места.
pub async fn check(desk: &crate::Desk) -> CheckOutcome {
    let s = DiskSettings::load(&desk.paths.data_dir);
    let keep = warm::cache_keep(desk);
    let data = desk.paths.data_dir.clone();
    let o = {
        let s = s.clone();
        tokio::task::spawn_blocking(move || {
            let d = data.clone();
            check_dirs(&data, &keep, &s, || free_space(&d))
        })
        .await
        .unwrap_or_default()
    };
    apply(desk, &s, &o).await;
    o
}

async fn apply(desk: &crate::Desk, s: &DiskSettings, o: &CheckOutcome) {
    let still_low = o.free_after.is_some_and(|f| f < s.min_free_bytes());
    let notify = {
        let mut st = state().lock().unwrap();
        let changed = st.low != still_low || o.report.freed > 0;
        if o.report.freed > 0 || o.low {
            st.last_clean = Some(o.report.clone());
        }
        st.low = still_low;
        let due = o.low && st.notified.is_none_or(|t| t.elapsed() > RENOTIFY);
        if due {
            st.notified = Some(Instant::now());
        }
        if !still_low && !o.low {
            st.notified = None;
        }
        if changed || o.low {
            desk.bus.emit(DeskEvent::DiskChanged { low: still_low });
        }
        due
    };
    if o.report.freed > 0 {
        tracing::info!("место на диске ({}): освобождено {} МБ", o.report.reason, o.report.freed >> 20);
    }
    if o.low {
        let lang = desk.config().lang;
        let msg = low_message(s, o, lang);
        tracing::warn!("{msg}");
        if notify {
            let title = lang.tr("S.L.V.S.: мало места на диске", "S.L.V.S.: low disk space");
            let m = PushMessage { title: title.into(), body: msg, url: "#/p/_disk/settings".into(), tag: "disk-low".into() };
            desk.push.notify(&m, None, true).await;
        }
    }
}

fn gb(b: u64, lang: Lang) -> String {
    match lang {
        Lang::Ru => format!("{:.1} ГБ", b as f64 / GB).replace('.', ","),
        Lang::En => format!("{:.1} GB", b as f64 / GB),
    }
}

fn low_message(s: &DiskSettings, o: &CheckOutcome, lang: Lang) -> String {
    let before = o.free_before.map(|b| gb(b, lang)).unwrap_or_else(|| "?".into());
    let after = o.free_after.map(|b| gb(b, lang)).unwrap_or_else(|| "?".into());
    let (min, freed) = (gb(s.min_free_bytes(), lang), gb(o.report.freed, lang));
    let mut m = match lang {
        Lang::Ru => format!("Свободно {before} (порог {min}). Авточистка освободила {freed}: свободно {after}."),
        Lang::En => format!("Free: {before} (threshold {min}). Auto-cleanup freed {freed}: {after} free."),
    };
    if o.free_after.is_some_and(|f| f < s.min_free_bytes()) {
        m.push_str(lang.tr(
            " Этого мало — посмотри кэши yarn/uv и target в настройках «Место на диске».",
            " That is not enough — check the yarn/uv caches and target in the \"Disk space\" settings.",
        ));
    }
    m
}

/// Перед прогревом worktree: если места меньше порога — авточистка; ответ — сколько можно занять
/// копиями, не опустив свободное место ниже порога, и заметка для журнала задачи.
pub async fn before_warm(desk: &crate::Desk) -> (u64, Option<String>) {
    let s = DiskSettings::load(&desk.paths.data_dir);
    let data = desk.paths.data_dir.clone();
    let Some(free) = tokio::task::spawn_blocking(move || free_space(&data)).await.ok().flatten() else { return (u64::MAX, None) };
    let min = s.min_free_bytes();
    if free >= min {
        return (free - min, None);
    }
    let o = check(desk).await;
    let after = o.free_after.unwrap_or(free);
    let lang = desk.config().lang;
    (after.saturating_sub(min), Some(format!("{}: {}", lang.tr("мало места на диске", "low disk space"), low_message(&s, &o, lang))))
}

/// Фоновая проверка: через минуту после старта и раз в [`CHECK_EVERY`].
pub fn spawn(desk: &Arc<crate::Desk>) -> tokio::task::JoinHandle<()> {
    let desk = desk.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            check(&desk).await;
            tokio::time::sleep(CHECK_EVERY).await;
        }
    })
}

// ---------- замер ----------

/// Кэш вне панели: только размер и команда очистки.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct External {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheUsage {
    pub total: u64,
    /// Базы репозиториев — не удаляются.
    pub base: u64,
    /// Копии задач в Running/Review и с идущим ходом — не удаляются.
    pub active: u64,
    /// Остальные копии — уходят по потолку и «Очистить сейчас».
    pub other: u64,
    pub copies: usize,
}

/// Кэш сборок по видам.
pub fn cache_usage(cache_root: &Path, keep: &CacheKeep) -> CacheUsage {
    let mut u = CacheUsage::default();
    for proj in std::fs::read_dir(cache_root).into_iter().flatten().flatten() {
        let seg = proj.file_name().to_string_lossy().into_owned();
        let known = keep.projects.contains(&seg);
        for repo in std::fs::read_dir(proj.path()).into_iter().flatten().flatten() {
            let base = warm::dir_size(&repo.path().join("base"));
            if known {
                u.base += base;
            } else {
                u.other += base;
            }
            for t in std::fs::read_dir(repo.path().join("tasks")).into_iter().flatten().flatten() {
                let size = warm::dir_size(&t.path());
                u.copies += 1;
                if keep.active.contains(&(seg.clone(), t.file_name().to_string_lossy().into_owned())) {
                    u.active += size;
                } else {
                    u.other += size;
                }
            }
        }
    }
    u.total = warm::dir_size(cache_root);
    u
}

/// yarn, uv и `target` репозиториев проектов (в корне и на уровень ниже — `desk-rs/target`).
fn external(home: &Path, repos: &[String]) -> Vec<External> {
    let mut out = Vec::new();
    for (name, dir, cmd) in [("yarn", ".cache/yarn", "yarn cache clean"), ("uv", ".cache/uv", "uv cache clean")] {
        let p = home.join(dir);
        if p.exists() {
            out.push(External { name: name.into(), path: p.display().to_string(), bytes: warm::dir_size(&p), command: cmd.into() });
        }
    }
    let mut seen = std::collections::HashSet::new();
    for repo in repos {
        let r = Path::new(repo);
        let mut dirs = vec![r.to_path_buf()];
        dirs.extend(std::fs::read_dir(r).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
        for d in dirs {
            let t = d.join("target");
            if d.join("Cargo.toml").exists() && t.is_dir() && seen.insert(t.clone()) {
                out.push(External {
                    name: format!("target {}", d.strip_prefix(r.parent().unwrap_or(r)).unwrap_or(&d).display()),
                    path: t.display().to_string(),
                    bytes: warm::dir_size(&t),
                    command: format!("cd {} && cargo clean", d.display()),
                });
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub settings: DiskSettings,
    pub defaults: DiskSettings,
    pub data_dir: String,
    pub free: Option<u64>,
    pub low: bool,
    pub cache: CacheUsage,
    pub logs: u64,
    pub log_files: usize,
    pub external: Vec<External>,
    pub last_clean: Option<CleanReport>,
}

pub async fn usage(desk: &crate::Desk, refresh: bool) -> Usage {
    let s = DiskSettings::load(&desk.paths.data_dir);
    let keep = warm::cache_keep(desk);
    let data = desk.paths.data_dir.clone();
    let repos: Vec<String> = desk.config().projects.iter().flat_map(|p| p.repos.clone()).collect();
    let home = desk.env.var("HOME").map(PathBuf::from).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
    let cached = {
        let st = state().lock().unwrap();
        st.external.as_ref().filter(|(t, _)| !refresh && t.elapsed() < EXTERNAL_TTL).map(|(_, e)| e.clone())
    };
    let (free, cache, (logs, log_files), ext) = tokio::task::spawn_blocking(move || {
        let ext = cached.unwrap_or_else(|| external(&home, &repos));
        (free_space(&data), cache_usage(&data.join("cache"), &keep), daylog::logs_size(&daylog::logs_dir(&data)), ext)
    })
    .await
    .unwrap_or_default();
    let mut st = state().lock().unwrap();
    st.external = Some((Instant::now(), ext.clone()));
    if let Some(f) = free {
        st.low = f < s.min_free_bytes();
    }
    Usage {
        settings: s,
        defaults: DiskSettings::default(),
        data_dir: desk.paths.data_dir.display().to_string(),
        free,
        low: st.low,
        cache,
        logs,
        log_files,
        external: ext,
        last_clean: st.last_clean.clone(),
    }
}

// ---------- API ----------

type ApiResult = Result<Response, ApiError>;

#[derive(Deserialize, Default)]
struct UsageQuery {
    #[serde(default)]
    refresh: Option<String>,
}

/// `GET /api/disk[?refresh=1]` — занятое место, настройки, последняя чистка.
async fn get_route(State(desk): State<AppState>, Query(q): Query<UsageQuery>) -> ApiResult {
    Ok(Json(usage(&desk, q.refresh.is_some()).await).into_response())
}

/// Свободное место сейчас против порога — дёшево, без обхода папок.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub low: bool,
    pub free: Option<u64>,
    pub min_free: u64,
}

/// Мало ли места: плашка в шапке (`/api/disk/status`) и центр проблем (`problems`).
pub async fn space(desk: &crate::Desk) -> Space {
    let s = DiskSettings::load(&desk.paths.data_dir);
    let data = desk.paths.data_dir.clone();
    let free = tokio::task::spawn_blocking(move || free_space(&data)).await.ok().flatten();
    let mut st = state().lock().unwrap();
    if let Some(f) = free {
        st.low = f < s.min_free_bytes();
    }
    Space { low: st.low, free, min_free: s.min_free_bytes() }
}

/// `GET /api/disk/status` — дёшево (без обхода папок): для плашки «мало места» в шапке.
async fn status_route(State(desk): State<AppState>) -> ApiResult {
    let sp = space(&desk).await;
    let last_clean = state().lock().unwrap().last_clean.clone();
    let body = serde_json::json!({ "low": sp.low, "free": sp.free, "minFree": sp.min_free, "lastClean": last_clean });
    Ok(Json(body).into_response())
}

/// `POST /api/disk/settings { buildCacheMaxGb?, logKeepDays?, logMaxMb?, minFreeGb? }` — потолки;
/// сразу же плановая чистка по новым значениям.
async fn settings_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let lang = desk.config().lang;
    let patch: serde_json::Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("{}: {e}", lang.tr("Некорректный JSON", "Invalid JSON"))))?;
    let mut cur = serde_json::to_value(DiskSettings::load(&desk.paths.data_dir)).unwrap_or_default();
    if let (Some(c), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            if c.contains_key(k) {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    let s: DiskSettings = serde_json::from_value(cur).map_err(|e| ApiError::new(400, format!("{}: {e}", lang.tr("Некорректные потолки", "Invalid limits"))))?;
    s.save(&desk.paths.data_dir).map_err(|e| ApiError::new(500, format!("disk.json: {e}")))?;
    check(&desk).await;
    Ok(Json(usage(&desk, false).await).into_response())
}

/// `POST /api/disk/clean` — «Очистить сейчас»: все копии кэша, кроме Running/Review и баз, и журналы
/// по потолкам. yarn/uv не трогаются.
async fn clean_route(State(desk): State<AppState>) -> ApiResult {
    let s = DiskSettings::load(&desk.paths.data_dir);
    let keep = warm::cache_keep(&desk);
    let data = desk.paths.data_dir.clone();
    let r = tokio::task::spawn_blocking(move || clean_dirs(&data, &keep, &s, 0, "manual")).await.map_err(|e| ApiError::new(500, e.to_string()))?;
    tracing::info!("место на диске: «Очистить сейчас» освободила {} МБ", r.freed >> 20);
    state().lock().unwrap().last_clean = Some(r.clone());
    desk.bus.emit(DeskEvent::DiskChanged { low: state().lock().unwrap().low });
    let u = usage(&desk, false).await;
    Ok(Json(serde_json::json!({ "report": r, "usage": u })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/disk", get(get_route))
        .route("/api/disk/status", get(status_route)).route("/api/disk/settings", post(settings_route)).route("/api/disk/clean", post(clean_route))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn put(p: &Path, n: usize, age_h: u64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![0u8; n]).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_h * 3600);
        std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
        for d in p.ancestors().skip(1).take(4) {
            let _ = std::fs::File::open(d).and_then(|f| f.set_modified(t));
        }
    }

    fn keep() -> CacheKeep {
        CacheKeep {
            active: [("p".to_string(), "run".to_string())].into(),
            known: [("p".to_string(), "done".to_string())].into(),
            projects: ["p".to_string()].into(),
        }
    }

    #[test]
    fn settings_defaults_and_sanitize() {
        let d = tempfile::tempdir().unwrap();
        let s = DiskSettings::load(d.path());
        assert_eq!(s, DiskSettings::default());
        assert_eq!((s.cache_max_bytes(), s.log_max_bytes(), s.min_free_bytes()), (6 << 30, 300 << 20, 3 << 30));
        std::fs::write(d.path().join("disk.json"), r#"{"buildCacheMaxGb": 2.5, "logKeepDays": 0, "logMaxMb": 5}"#).unwrap();
        let s = DiskSettings::load(d.path());
        assert_eq!((s.build_cache_max_gb, s.log_keep_days, s.log_max_mb, s.min_free_gb), (2.5, 1, 10, 3.0));
        DiskSettings { min_free_gb: 1.0, ..s }.save(d.path()).unwrap();
        assert_eq!(DiskSettings::load(d.path()).min_free_gb, 1.0);
    }

    #[test]
    fn low_space_triggers_full_clean_keeping_active_and_base() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        put(&data.join("cache/p/r/tasks/run/target/debug/f"), 1000, 50);
        put(&data.join("cache/p/r/tasks/done/target/debug/f"), 1000, 1);
        put(&data.join("cache/p/r/base/debug/f"), 1000, 90);
        put(&data.join("logs/desk-2026-10-01.log"), 100, 40 * 24);
        let s = DiskSettings::default();
        // Места хватает, кэш под потолком: ничего не удаляется, кроме старого журнала.
        let o = check_dirs(data, &keep(), &s, || Some(100 << 30));
        assert!(!o.low && o.report.cache.removed.is_empty() && o.report.reason == "cap");
        assert_eq!(o.report.logs.removed, vec!["desk-2026-10-01.log".to_string()]);
        assert!(data.join("cache/p/r/tasks/done").exists());
        // Свободно меньше порога: авточистка всего, что можно; активная копия и база — на месте.
        let free = std::cell::Cell::new(1u64 << 30);
        let o = check_dirs(data, &keep(), &s, || {
            let f = free.get();
            free.set(f + 1000);
            Some(f)
        });
        assert!(o.low && o.report.reason == "low", "{o:?}");
        assert!(!data.join("cache/p/r/tasks/done").exists());
        assert!(data.join("cache/p/r/tasks/run/target/debug/f").exists() && data.join("cache/p/r/base/debug/f").exists());
        assert_eq!(o.free_after, Some((1 << 30) + 1000));
        assert!(low_message(&s, &o, Lang::Ru).contains("Этого мало"));
    }

    #[test]
    fn usage_splits_cache_and_never_deletes_external() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        put(&data.join("cache/p/r/tasks/run/target/f"), 100, 0);
        put(&data.join("cache/p/r/tasks/done/target/f"), 200, 0);
        put(&data.join("cache/p/r/base/f"), 300, 0);
        put(&data.join("cache/gone/r/base/f"), 400, 0);
        let u = cache_usage(&data.join("cache"), &keep());
        assert_eq!((u.active, u.base, u.other, u.copies), (100, 300, 600, 2));
        assert!(u.total >= 1000);
        let home = data.join("home");
        put(&home.join(".cache/yarn/v6/pkg"), 500, 0);
        put(&home.join(".cache/uv/wheels/w"), 50, 0);
        let repo = data.join("repo");
        put(&repo.join("desk-rs/Cargo.toml"), 1, 0);
        put(&repo.join("desk-rs/target/debug/x"), 70, 0);
        let e = external(&home, &[repo.display().to_string()]);
        let names: Vec<_> = e.iter().map(|x| (x.name.as_str(), x.bytes)).collect();
        assert_eq!(names, vec![("yarn", 500), ("uv", 50), ("target repo/desk-rs", 70)], "{e:?}");
        assert!(e[0].command.contains("yarn cache clean"));
        // «Очистить сейчас» (max 0) не трогает yarn/uv/target репозиториев.
        let r = clean_dirs(data, &keep(), &DiskSettings::default(), 0, "manual");
        assert!(r.cache.removed.iter().any(|x| x.contains("done")) && r.cache.removed.iter().any(|x| x.starts_with("gone")));
        assert!(home.join(".cache/yarn/v6/pkg").exists() && home.join(".cache/uv/wheels/w").exists() && repo.join("desk-rs/target/debug/x").exists());
        assert!(data.join("cache/p/r/base/f").exists() && data.join("cache/p/r/tasks/run/target/f").exists());
    }
}
