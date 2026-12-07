//! Мелочи: JSON-файлы, время, обрезка текста.

use std::path::Path;

use anyhow::Context;
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Время как у `new Date().toISOString()`: `2026-11-10T07:17:35.631Z`.
pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Читает JSON; нет файла или он битый — значение по умолчанию (как `load()` в TS).
pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("{} не разобран: {e}", path.display());
            T::default()
        }),
        Err(_) => T::default(),
    }
}

/// Читает JSON; нет файла или он битый — `None`.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Атомарная запись: временный файл рядом и `rename`, недописанного файла не бывает; папка
/// создаётся. Права — как у нового файла (umask).
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_atomic_inner(path, bytes.as_ref(), None)
}

/// Атомарная запись секретов: файл только для владельца (0600), с `fsync`.
pub fn write_atomic_private(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_atomic_inner(path, bytes.as_ref(), Some(0o600))
}

/// Атомарная запись с заданными правами (unix; на других ОС права не трогаются), с `fsync`.
pub fn write_atomic_mode(path: &Path, bytes: impl AsRef<[u8]>, mode: u32) -> std::io::Result<()> {
    write_atomic_inner(path, bytes.as_ref(), Some(mode))
}

fn write_atomic_inner(path: &Path, bytes: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    // Своё имя на каждую запись: два одновременных писателя не затирают друг другу временный файл.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let res = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(m) = mode {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(m);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        if let Some(_m) = mode {
            // `mode()` при создании режется umask — выставить точно.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(std::fs::Permissions::from_mode(_m))?;
            }
            f.sync_all()?;
        }
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Пишет JSON с отступом 2 (как `JSON.stringify(x, null, 2)`), атомарно.
pub fn write_json_pretty<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    write_atomic(path, text).with_context(|| format!("запись {}", path.display()))
}

/// Как [`write_json_pretty`], но файл только для владельца (0600): токены, ключи, устройства.
pub fn write_json_private<T: Serialize + ?Sized>(path: &Path, value: &T) -> std::io::Result<()> {
    write_atomic_private(path, serde_json::to_string_pretty(value)?)
}

/// Без пробелов по краям и не длиннее `n` символов (обрезанное — с «…»).
pub fn clip_trimmed(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

pub const RESULT_LIMIT: usize = 8000;

/// Обрезает длинный вывод инструмента.
pub fn clip(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit).collect();
    format!("{head}\n… (обрезано, всего {count} символов)")
}
