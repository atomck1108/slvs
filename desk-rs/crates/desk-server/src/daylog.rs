//! Журнал сервера по дням: `DATA_DIR/logs/desk-<дата>.log` (то же, что в консоли, без цвета).
//! Журналы панели (`logs/`: дни сервера, `update-*.log`, `cliproxy.log`, `sessions/`) ротируются при
//! смене дня и в фоне (`disk.rs`): не старше N дней и не больше M МБ вместе ([`rotate`]).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Папка журналов: `DATA_DIR/logs`.
pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

struct Current {
    day: String,
    file: Option<File>,
}

/// Файл текущего дня; пишется из любых потоков.
#[derive(Clone)]
pub struct DayLog {
    dir: PathBuf,
    current: Arc<Mutex<Current>>,
}

impl DayLog {
    pub fn new(dir: PathBuf) -> DayLog {
        let _ = std::fs::create_dir_all(&dir);
        DayLog { dir, current: Arc::new(Mutex::new(Current { day: String::new(), file: None })) }
    }

    /// Путь журнала за день `day` (`YYYY-MM-DD`).
    pub fn path_for(&self, day: &str) -> PathBuf {
        self.dir.join(format!("desk-{day}.log"))
    }

    fn write_line(&self, buf: &[u8]) -> std::io::Result<()> {
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut cur = self.current.lock().unwrap();
        if cur.day != day || cur.file.is_none() {
            cur.file = OpenOptions::new().create(true).append(true).open(self.path_for(&day)).ok();
            cur.day = day.clone();
            // Без журнала: tracing отсюда зашёл бы в этот же замок.
            let s = self.dir.parent().map(crate::disk::DiskSettings::load).unwrap_or_default();
            rotate(&self.dir, s.log_keep(), s.log_max_bytes(), &day);
        }
        match cur.file.as_mut() {
            Some(f) => f.write_all(buf),
            None => Ok(()),
        }
    }
}

/// Журнал прокси (`cliproxy_admin`): его пишет чужой процесс через `O_APPEND`, поэтому файл не
/// переименовывается, а копируется хвостом в `cliproxy.log.1` и обрезается на месте.
pub const CLIPROXY_LOG: &str = "cliproxy.log";
/// Файл, в который писали недавно, — открыт живой сессией: удаляется только по возрасту.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// Итог ротации журналов.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogReport {
    pub before: u64,
    pub after: u64,
    pub removed: Vec<String>,
    pub truncated: Vec<String>,
}

struct LogFile {
    path: PathBuf,
    name: String,
    size: u64,
    mtime: SystemTime,
}

fn is_log(name: &str) -> bool {
    name.ends_with(".log") || name.rsplit_once(".log.").is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn log_files(dir: &Path) -> Vec<LogFile> {
    let mut out = Vec::new();
    for d in [dir.to_path_buf(), dir.join("sessions")] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(m) = e.metadata() else { continue };
            if m.is_file() && is_log(&name) {
                out.push(LogFile { path: e.path(), name, size: m.len(), mtime: m.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
            }
        }
    }
    out
}

/// Хвост `src` (не больше `keep` байт, с начала строки) — в `dst`, сам `src` — в ноль.
fn copy_truncate(src: &Path, dst: &Path, keep: u64) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = OpenOptions::new().read(true).write(true).open(src)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail)?;
    if len > keep {
        if let Some(nl) = tail.iter().position(|b| *b == b'\n') {
            tail.drain(..=nl);
        }
    }
    std::fs::write(dst, &tail)?;
    f.set_len(0)
}

/// Ротация `logs/` (и `logs/sessions/`): файлы старше `keep` удаляются; затем, пока вместе больше
/// `max` байт, — самые старые. Журнал сервера за `today`, `cliproxy.log` и недавно писавшиеся
/// файлы (живые сессии) не удаляются: большой `cliproxy.log` (больше четверти предела) уходит хвостом
/// в `.1`, а если и так не влезает — живые файлы обрезаются, крупные первыми.
/// Без `tracing`: вызывается и из записи журнала.
pub fn rotate(dir: &Path, keep: Duration, max: u64, today: &str) -> LogReport {
    let now = SystemTime::now();
    let mut r = LogReport { before: logs_size(dir).0, ..Default::default() };
    let current = format!("desk-{today}.log");
    let cliproxy = dir.join(CLIPROXY_LOG);
    let cliproxy_cap = (max / 4).max(1 << 20);
    if std::fs::metadata(&cliproxy).is_ok_and(|m| m.len() > cliproxy_cap) && copy_truncate(&cliproxy, &dir.join(format!("{CLIPROXY_LOG}.1")), cliproxy_cap / 2).is_ok() {
        r.truncated.push(CLIPROXY_LOG.into());
    }
    let mut files = log_files(dir);
    let age = |f: &LogFile| now.duration_since(f.mtime).unwrap_or_default();
    let pinned = |f: &LogFile| f.name == current || f.path == cliproxy;
    files.retain(|f| {
        if !pinned(f) && age(f) > keep && std::fs::remove_file(&f.path).is_ok() {
            r.removed.push(f.name.clone());
            return false;
        }
        true
    });
    let mut total: u64 = files.iter().map(|f| f.size).sum();
    files.sort_by_key(|f| f.mtime);
    files.retain(|f| {
        if total > max && !pinned(f) && age(f) > FRESH && std::fs::remove_file(&f.path).is_ok() {
            total -= f.size;
            r.removed.push(f.name.clone());
            return false;
        }
        true
    });
    files.sort_by_key(|f| std::cmp::Reverse(f.size));
    for f in &files {
        if total <= max {
            break;
        }
        if f.size > 0 && OpenOptions::new().write(true).open(&f.path).and_then(|h| h.set_len(0)).is_ok() {
            total -= f.size;
            r.truncated.push(f.name.clone());
        }
    }
    r.after = total;
    r
}

/// Размер журналов панели (`logs/` и `logs/sessions/`).
pub fn logs_size(dir: &Path) -> (u64, usize) {
    let f = log_files(dir);
    (f.iter().map(|f| f.size).sum(), f.len())
}

pub struct DayLogWriter(DayLog);

impl Write for DayLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write_line(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for DayLog {
    type Writer = DayLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        DayLogWriter(self.clone())
    }
}

/// Логи в консоль и в `DATA_DIR/logs/desk-<дата>.log`; уровень — `RUST_LOG` (по умолчанию `info`).
pub fn init_tracing(data_dir: &Path) {
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let file = DayLog::new(logs_dir(data_dir));
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter()))
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(file).with_filter(filter()))
        .try_init();
    install_panic_hook();
    tracing::info!(
        "S.L.V.S. {}: данные {}, журналы {} (сессии — в sessions/)",
        crate::VERSION,
        data_dir.display(),
        logs_dir(data_dir).display()
    );
}

/// Паника любого потока — в журнал дня с местом и трассой стека (раньше её видела только
/// консоль, а запрос просто обрывался).
pub fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let bt = std::backtrace::Backtrace::force_capture();
            let thread = std::thread::current().name().unwrap_or("?").to_string();
            tracing::error!("паника в потоке {thread}: {info}\n{bt}");
            prev(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_into_day_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = DayLog::new(logs_dir(dir.path()));
        let mut w = log.make_writer();
        w.write_all(b"hello\n").unwrap();
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert_eq!(std::fs::read_to_string(log.path_for(&day)).unwrap(), "hello\n");
    }

    fn put(dir: &Path, name: &str, n: usize, age_h: u64) -> PathBuf {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![b'x'; n]).unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age_h * 3600)).unwrap();
        p
    }

    #[test]
    fn rotate_by_age_then_by_total_size() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let day = Duration::from_secs(24 * 3600);
        put(dir, "desk-2026-11-01.log", 100, 20 * 24);
        put(dir, "sessions/2026-11-02-a.log", 100, 16 * 24);
        put(dir, "sessions/2026-11-02-a.log.1", 100, 16 * 24);
        put(dir, "update-20261101-000000.log", 100, 15 * 24);
        put(dir, "notes.txt", 100, 30 * 24);
        put(dir, "desk-2026-11-20.log", 3000, 3 * 24);
        put(dir, "sessions/2026-11-21-b.log", 3000, 2 * 24);
        put(dir, "desk-2026-11-23.log", 3000, 0);
        put(dir, "sessions/2026-11-23-live.log", 3000, 0);
        // 14 дней, без предела по размеру: уходят только старые журналы.
        let r = rotate(dir, 14 * day, u64::MAX, "2026-11-23");
        assert_eq!(r.removed.len(), 4, "{r:?}");
        assert!(dir.join("notes.txt").exists(), "не журнал — не трогается");
        assert!(dir.join("desk-2026-11-20.log").exists());
        // Предел 7000: старые файлы по давности, сегодняшний и живой остаются.
        let r = rotate(dir, 14 * day, 7000, "2026-11-23");
        assert!(r.after <= 7000, "{r:?}");
        assert!(!dir.join("desk-2026-11-20.log").exists() && !dir.join("sessions/2026-11-21-b.log").exists());
        assert!(dir.join("desk-2026-11-23.log").exists() && dir.join("sessions/2026-11-23-live.log").exists());
        // Предел меньше живых файлов: обрезаются, но остаются.
        let r = rotate(dir, 14 * day, 1000, "2026-11-23");
        assert!(r.after <= 1000 && dir.join("desk-2026-11-23.log").exists(), "{r:?}");
        assert_eq!(logs_size(dir).0, r.after);
    }

    #[test]
    fn cliproxy_log_truncated_in_place() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let line = "2026-11-23 строка журнала прокси\n";
        let p = dir.join(CLIPROXY_LOG);
        std::fs::write(&p, line.repeat(200_000)).unwrap();
        // Писатель держит файл открытым с O_APPEND — после обрезки пишет в начало.
        let mut w = OpenOptions::new().append(true).open(&p).unwrap();
        let max = 4 << 20;
        let r = rotate(dir, Duration::from_secs(14 * 24 * 3600), max, "2026-11-23");
        assert_eq!(r.truncated, vec![CLIPROXY_LOG.to_string()]);
        let tail = std::fs::read_to_string(dir.join("cliproxy.log.1")).unwrap();
        assert!(tail.len() as u64 <= (max / 4) / 2 && tail.starts_with("2026-11-23"), "хвост с начала строки");
        w.write_all(b"after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "after\n");
        assert!(r.after <= max);
    }
}
