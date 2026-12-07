//! Шина событий, кэш с TTL и мелочи — порт `util.ts`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::{BoxFuture, FutureExt, Shared};
use futures::StreamExt;
use tokio::sync::broadcast;

use crate::types::DeskEvent;

/// Атомарная запись и чтение файлов — одна реализация на desk-claude и desk-server.
pub use desk_claude::util::{read_json, write_atomic, write_atomic_mode, write_atomic_private, write_json_pretty, write_json_private};

/// Глобальные события панели: фронт слушает их через `/api/events`.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<DeskEvent>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Bus {
        let (tx, _) = broadcast::channel(256);
        Bus { tx }
    }

    pub fn emit(&self, event: DeskEvent) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeskEvent> {
        self.tx.subscribe()
    }
}

type Loaded<T> = Shared<BoxFuture<'static, Result<T, Arc<String>>>>;

struct Entry<T: Clone> {
    at: Instant,
    gen: u64,
    value: Loaded<T>,
}

/// Кэш с TTL: параллельные запросы делят один вызов, ошибка не кэшируется.
pub struct TtlCache<T: Clone + Send + Sync + 'static> {
    ttl: Duration,
    gen: AtomicU64,
    entries: Arc<Mutex<HashMap<String, Entry<T>>>>,
}

impl<T: Clone + Send + Sync + 'static> TtlCache<T> {
    pub fn new(ttl: Duration) -> TtlCache<T> {
        TtlCache { ttl, gen: AtomicU64::new(0), entries: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub async fn get<F, Fut>(&self, key: &str, load: F, fresh: bool) -> anyhow::Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let shared = {
            let mut entries = self.entries.lock().unwrap();
            match entries.get(key) {
                Some(hit) if !fresh && hit.at.elapsed() < self.ttl => hit.value.clone(),
                _ => {
                    // Протухшие записи (задачи Redmine, ветки, которых больше не спрашивают) не копим.
                    let ttl = self.ttl;
                    entries.retain(|_, e| e.at.elapsed() < ttl);
                    let gen = self.gen.fetch_add(1, Ordering::Relaxed);
                    // Загрузка — отдельной задачей: завершится, даже если запрос оборвали.
                    let task = tokio::spawn(load());
                    let entries_ref = Arc::clone(&self.entries);
                    let owned_key = key.to_string();
                    let fut: BoxFuture<'static, Result<T, Arc<String>>> = async move {
                        let result = match task.await {
                            Ok(Ok(v)) => Ok(v),
                            Ok(Err(e)) => Err(Arc::new(format!("{e:#}"))),
                            Err(e) => Err(Arc::new(e.to_string())),
                        };
                        if result.is_err() {
                            let mut entries = entries_ref.lock().unwrap();
                            if entries.get(&owned_key).map(|e| e.gen) == Some(gen) {
                                entries.remove(&owned_key);
                            }
                        }
                        result
                    }
                    .boxed();
                    let shared = fut.shared();
                    entries.insert(key.to_string(), Entry { at: Instant::now(), gen, value: shared.clone() });
                    shared
                }
            }
        };
        shared.await.map_err(|e| anyhow::anyhow!("{}", e))
    }

    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }
}

/// Отметка файла: время правки, размер и (на unix) inode; `None` — файла нет.
pub type FileStamp = Option<(Option<std::time::SystemTime>, u64, u64)>;

pub fn file_stamp(path: &std::path::Path) -> FileStamp {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let ino = 0;
    Some((m.modified().ok(), m.len(), ino))
}

/// Разбор файлов в памяти: файл перечитывается, только когда сменилась его отметка. Отметке
/// свежей правки (последние 2 с) не верим: часы файловой системы грубые, две записи одного размера
/// подряд дали бы одну отметку.
pub struct FileCache<T> {
    entries: Mutex<std::collections::BTreeMap<std::path::PathBuf, (FileStamp, T)>>,
}

impl<T: Clone> Default for FileCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> FileCache<T> {
    pub const fn new() -> FileCache<T> {
        FileCache { entries: Mutex::new(std::collections::BTreeMap::new()) }
    }

    pub fn get(&self, path: &std::path::Path, load: impl FnOnce(&std::path::Path) -> T) -> T {
        let stamp = file_stamp(path);
        let settled = stamp.is_none_or(|(t, _, _)| t.and_then(|t| t.elapsed().ok()).is_some_and(|d| d >= Duration::from_secs(2)));
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((s, v)) = g.get(path) {
            if settled && *s == stamp {
                return v.clone();
            }
        }
        let v = load(path);
        g.insert(path.to_path_buf(), (stamp, v.clone()));
        v
    }

    /// Файл записан своим кодом: следующий `get` перечитает его.
    pub fn invalidate(&self, path: &std::path::Path) {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).remove(path);
    }
}

/// Как `mapLimit`: не больше `limit` одновременно, порядок результатов сохраняется.
pub async fn map_limit<I, T, R, F, Fut>(items: I, limit: usize, f: F) -> Vec<R>
where
    I: IntoIterator<Item = T>,
    F: FnMut(T) -> Fut,
    Fut: Future<Output = R>,
{
    futures::stream::iter(items).map(f).buffered(limit.max(1)).collect().await
}

/// ISO 8601 с миллисекундами в UTC, как `Date.toISOString()`.
/// POST без тела на свой же локальный API (меню трея → `/api/update/check`).
pub async fn http_post_local(url: &str, timeout: std::time::Duration) -> anyhow::Result<()> {
    let res = reqwest::Client::new().post(url).timeout(timeout).send().await?;
    anyhow::ensure!(res.status().is_success(), "HTTP {}", res.status());
    Ok(())
}

pub fn iso_now() -> String {
    iso(chrono::Utc::now())
}

pub fn iso(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn iso_from_millis(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(iso).unwrap_or_default()
}

pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `Date.parse` для ISO-строк; `None` — не дата.
pub fn parse_date_ms(s: &str) -> Option<i64> {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(t.timestamp_millis());
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    None
}

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Склонение «1 файл / 2 файла / 5 файлов».
pub fn plural(n: i64, one: &str, few: &str, many: &str) -> String {
    let m10 = n % 10;
    let m100 = n % 100;
    let word = if m10 == 1 && m100 != 11 {
        one
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        few
    } else {
        many
    };
    format!("{n} {word}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn file_cache_rereads_only_changed_files() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a.txt");
        let old = std::time::SystemTime::now() - Duration::from_secs(60);
        let age = |f: &std::path::Path| std::fs::File::options().write(true).open(f).unwrap().set_modified(old).unwrap();
        let cache: FileCache<String> = FileCache::new();
        let loads = AtomicUsize::new(0);
        let get = || cache.get(&f, |p| {
            loads.fetch_add(1, Ordering::SeqCst);
            std::fs::read_to_string(p).unwrap_or_default()
        });
        assert_eq!(get(), "");
        std::fs::write(&f, "one").unwrap();
        // Свежей правке не верим: тот же размер сразу после записи всё равно перечитывается.
        assert_eq!(get(), "one");
        std::fs::write(&f, "two").unwrap();
        assert_eq!(get(), "two");
        age(&f);
        let before = loads.load(Ordering::SeqCst);
        assert_eq!((get(), get()), ("two".into(), "two".into()));
        assert_eq!(loads.load(Ordering::SeqCst), before + 1, "неизменный файл читается один раз");
        std::fs::write(&f, "three").unwrap();
        age(&f);
        assert_eq!(get(), "three", "правка снаружи подхвачена по отметке");
        cache.invalidate(&f);
        let before = loads.load(Ordering::SeqCst);
        assert_eq!(get(), "three");
        assert_eq!(loads.load(Ordering::SeqCst), before + 1, "после invalidate файл перечитан");
        std::fs::remove_file(&f).unwrap();
        assert_eq!(get(), "");
    }

    #[tokio::test]
    async fn cache_shares_and_expires() {
        let cache: TtlCache<usize> = TtlCache::new(Duration::from_millis(50));
        let calls = Arc::new(AtomicUsize::new(0));
        let load = |calls: Arc<AtomicUsize>| move || async move { Ok(calls.fetch_add(1, Ordering::SeqCst) + 1) };
        let (a, b) = tokio::join!(cache.get("k", load(calls.clone()), false), cache.get("k", load(calls.clone()), false));
        assert_eq!((a.unwrap(), b.unwrap()), (1, 1));
        assert_eq!(cache.get("k", load(calls.clone()), true).await.unwrap(), 2);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(cache.get("k", load(calls.clone()), false).await.unwrap(), 3);
    }

    #[tokio::test]
    async fn cache_does_not_keep_errors() {
        let cache: TtlCache<u8> = TtlCache::new(Duration::from_secs(60));
        assert!(cache.get("k", || async { anyhow::bail!("нет") }, false).await.is_err());
        assert_eq!(cache.get("k", || async { Ok(7) }, false).await.unwrap(), 7);
    }

    #[test]
    fn plural_forms() {
        assert_eq!(plural(1, "файл", "файла", "файлов"), "1 файл");
        assert_eq!(plural(3, "файл", "файла", "файлов"), "3 файла");
        assert_eq!(plural(12, "файл", "файла", "файлов"), "12 файлов");
        assert_eq!(plural(21, "файл", "файла", "файлов"), "21 файл");
    }

    #[test]
    fn uri_component() {
        assert_eq!(encode_uri_component("note:a b/ж"), "note%3Aa%20b%2F%D0%B6");
    }
}
