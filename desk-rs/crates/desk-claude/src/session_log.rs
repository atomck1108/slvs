//! Журнал одной сессии: `DATA_DIR/logs/sessions/<дата>-<id сессии>.log`.
//!
//! Что пишется: запуск `claude` (аргументы, имена переменных окружения, модель, режим), каждая строка
//! stdout кратко (тип, подтип, размер; дельты стрима сворачиваются в одну строку), `api_retry` и ошибки
//! целиком, stderr построчно, код выхода, сообщения владельца (размер, вложения, «в очереди» или
//! «доставлено») и время хода: отправка → первое событие → первый текст → итог.
//! Содержимое сообщений и ответов не пишется — только размеры.
//!
//! Файл больше [`MAX_LOG`] переименовывается в `….log.1` (прежний `.1` теряется) и начинается заново.
//! Журналы старше [`KEEP_DAYS`] дней удаляются при открытии нового.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Предел одного файла журнала.
pub const MAX_LOG: u64 = 5 * 1024 * 1024;
/// Сколько дней хранить журналы.
pub const KEEP_DAYS: u64 = 14;
/// Длинное поле (ошибка, stderr, сырая строка) обрезается до стольких байт.
pub const MAX_FIELD: usize = 8 * 1024;

struct Run {
    kind: String,
    count: u64,
    bytes: u64,
    last: String,
}

struct State {
    file: Option<File>,
    size: u64,
    run: Option<Run>,
    max: u64,
}

pub struct SessionLog {
    path: Option<PathBuf>,
    state: Mutex<State>,
}

fn stamp() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Обрезает строку до `max` байт по границе символа.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

impl std::fmt::Debug for SessionLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionLog").field("path", &self.path).finish()
    }
}

impl SessionLog {
    /// Журнал сессии `session_id` в папке `dir` (создаётся). Не открылся — журнал молчит.
    pub fn open(dir: &Path, session_id: &str) -> Arc<SessionLog> {
        Self::open_with_limit(dir, session_id, MAX_LOG)
    }

    pub fn open_with_limit(dir: &Path, session_id: &str, max: u64) -> Arc<SessionLog> {
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::warn!("журнал сессии: папка {}: {e}", dir.display());
            return Self::disabled();
        }
        cleanup(dir, Duration::from_secs(KEEP_DAYS * 24 * 60 * 60));
        let name = format!("{}-{}.log", chrono::Local::now().format("%Y-%m-%d"), safe_id(session_id));
        let path = dir.join(name);
        let file = OpenOptions::new().create(true).append(true).open(&path);
        let (file, size) = match file {
            Ok(f) => {
                let size = f.metadata().map(|m| m.len()).unwrap_or(0);
                (Some(f), size)
            }
            Err(e) => {
                tracing::warn!("журнал сессии {}: {e}", path.display());
                (None, 0)
            }
        };
        Arc::new(SessionLog { path: Some(path), state: Mutex::new(State { file, size, run: None, max }) })
    }

    /// Журнал, который ничего не пишет (нет папки данных, тесты).
    pub fn disabled() -> Arc<SessionLog> {
        Arc::new(SessionLog { path: None, state: Mutex::new(State { file: None, size: 0, run: None, max: MAX_LOG }) })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Строка журнала: `время  вид  текст`; продолжения многострочного текста — с отступом.
    pub fn write(&self, kind: &str, text: &str) {
        let mut st = self.state.lock().unwrap();
        if st.file.is_none() {
            return;
        }
        Self::flush_run(&mut st, self.path.as_deref());
        Self::put(&mut st, self.path.as_deref(), kind, text);
    }

    /// Повторяющееся событие (дельты стрима): первое пишется сразу, остальные сворачиваются в
    /// одну строку «ещё ×N», которая пишется, когда приходит событие другого вида.
    pub fn repeat(&self, kind: &str, bytes: usize) {
        let mut st = self.state.lock().unwrap();
        if st.file.is_none() {
            return;
        }
        if let Some(run) = st.run.as_mut().filter(|r| r.kind == kind) {
            run.count += 1;
            run.bytes += bytes as u64;
            run.last = stamp();
            return;
        }
        Self::flush_run(&mut st, self.path.as_deref());
        Self::put(&mut st, self.path.as_deref(), "stdout", &format!("{kind} ({bytes} Б)"));
        st.run = Some(Run { kind: kind.to_string(), count: 0, bytes: 0, last: String::new() });
    }

    fn flush_run(st: &mut State, path: Option<&Path>) {
        let Some(run) = st.run.take() else { return };
        if run.count > 0 {
            let text = format!("{} ещё ×{} ({} Б), последнее в {}", run.kind, run.count, run.bytes, run.last);
            Self::put(st, path, "stdout", &text);
        }
    }

    fn put(st: &mut State, path: Option<&Path>, kind: &str, text: &str) {
        let text = clip(text, MAX_FIELD);
        let body = text.trim_end().replace('\n', "\n    ");
        let line = format!("{}  {kind:<8} {body}\n", stamp());
        if st.size + line.len() as u64 > st.max {
            if let Some(path) = path {
                st.file = None;
                let old = rotated(path);
                let _ = std::fs::rename(path, &old);
                st.file = OpenOptions::new().create(true).append(true).open(path).ok();
                st.size = 0;
            }
        }
        if let Some(f) = st.file.as_mut() {
            if f.write_all(line.as_bytes()).is_ok() {
                st.size += line.len() as u64;
            }
        }
    }
}

impl Drop for SessionLog {
    fn drop(&mut self) {
        let path = self.path.clone();
        if let Ok(mut st) = self.state.lock() {
            Self::flush_run(&mut st, path.as_deref());
        }
    }
}

fn rotated(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

fn safe_id(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Удаляет журналы (`*.log`, `*.log.1`) старше `max_age`.
pub fn cleanup(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".log") || name.ends_with(".log.1")) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > max_age);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Самый свежий журнал сессии `session_id` в `dir`.
pub fn find(dir: &Path, session_id: &str) -> Option<PathBuf> {
    let suffix = format!("-{}.log", safe_id(session_id));
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(&suffix))
        .map(|e| e.path())
        .collect();
    found.sort();
    found.pop()
}

/// Последние `max_bytes` журнала (с целой первой строки). Если файл короче, а есть `.1` — его хвост первым.
pub fn tail(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let mut out = String::new();
    let len = std::fs::metadata(path)?.len();
    if len < max_bytes {
        let old = rotated(path);
        if old.is_file() {
            out.push_str(&read_tail(&old, max_bytes - len)?);
        }
    }
    out.push_str(&read_tail(path, max_bytes)?);
    Ok(out)
}

fn read_tail(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        if let Some(nl) = text.find('\n') {
            text = text[nl + 1..].to_string();
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_collapses_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let log = SessionLog::open_with_limit(dir.path(), "abc", 600);
        let path = log.path().unwrap().to_path_buf();
        assert!(path.file_name().unwrap().to_string_lossy().ends_with("-abc.log"));
        log.write("spawn", "claude --model x\nвторая строка");
        for _ in 0..5 {
            log.repeat("stream_event/content_block_delta", 10);
        }
        log.write("result", "success");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("spawn    claude --model x\n    вторая строка"), "{text}");
        assert!(text.contains("content_block_delta (10 Б)"), "{text}");
        assert!(text.contains("ещё ×4 (40 Б)"), "{text}");
        assert!(text.find("ещё ×4").unwrap() < text.find("result").unwrap());
        // Предел 600 байт: несколько строк — и файл переезжает в .1.
        for i in 0..20 {
            log.write("stderr", &format!("строка {i}"));
        }
        assert!(rotated(&path).is_file());
        assert!(std::fs::metadata(&path).unwrap().len() <= 600);
        let t = tail(&path, 10_000).unwrap();
        assert!(t.contains("строка 19"), "{t}");
        assert_eq!(find(dir.path(), "abc"), Some(path.clone()));
        assert_eq!(find(dir.path(), "zzz"), None);
        // Хвост — целыми строками.
        let short = tail(&path, 150).unwrap();
        assert!(short.len() <= 150 && !short.is_empty(), "{short:?}");
        assert!(short.lines().all(|l| l.starts_with("20") || l.starts_with("    ")), "{short:?}");
    }

    #[test]
    fn cleanup_removes_old_only() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("2020-01-01-x.log");
        std::fs::write(&old, "x").unwrap();
        let f = File::options().write(true).open(&old).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(30 * 24 * 3600)).unwrap();
        let fresh = dir.path().join("2026-01-01-y.log");
        std::fs::write(&fresh, "y").unwrap();
        let other = dir.path().join("keep.txt");
        std::fs::write(&other, "z").unwrap();
        cleanup(dir.path(), Duration::from_secs(KEEP_DAYS * 24 * 3600));
        assert!(!old.exists());
        assert!(fresh.exists() && other.exists());
    }

    #[test]
    fn disabled_is_silent() {
        let log = SessionLog::disabled();
        log.write("x", "y");
        log.repeat("x", 1);
        assert!(log.path().is_none());
    }
}
