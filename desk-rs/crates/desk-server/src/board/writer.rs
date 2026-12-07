//! Запись досок на диск в своём потоке: сериализация и `fs` — вне замка досок и вне потоков
//! tokio. На проект в очереди лежит только последний снимок (новый заменяет незаписанный
//! старый); поток один, поэтому записи одного проекта идут по порядку и последней на диске
//! оказывается последняя версия. `flush` ждёт, пока очередь опустеет (остановка сервера, `Drop`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::store::{self, BoardFile};

/// Сколько поток ждёт новых записей, прежде чем завершиться (следующая запись запустит новый).
const IDLE: Duration = Duration::from_secs(30);
/// Пауза перед повтором неудачной записи.
const RETRY: Duration = Duration::from_secs(2);
/// Сколько `Drop` ждёт записи очереди.
const DROP_FLUSH: Duration = Duration::from_secs(10);

#[derive(Default)]
struct State {
    /// Проект → последний ещё не записанный снимок.
    pending: HashMap<String, Arc<BoardFile>>,
    /// Проект, который пишется сейчас.
    writing: Option<String>,
    /// Поток записи жив.
    running: bool,
    /// Писатель закрыт: поток выходит, как только очередь пуста.
    closed: bool,
}

struct Shared {
    data_dir: PathBuf,
    state: Mutex<State>,
    /// И «есть работа» (для потока), и «записано» (для `flush`).
    cv: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(super) struct Writer(Arc<Shared>);

impl Writer {
    pub fn new(data_dir: &Path) -> Writer {
        Writer(Arc::new(Shared { data_dir: data_dir.to_path_buf(), state: Mutex::new(State::default()), cv: Condvar::new() }))
    }

    /// Поставить снимок доски в очередь записи. Порядок вызовов для проекта = порядок версий:
    /// звать под замком досок, сразу после замены доски в памяти.
    pub fn submit(&self, pid: &str, board: Arc<BoardFile>) {
        let mut st = self.0.lock();
        st.pending.insert(pid.to_string(), board);
        if !st.running {
            let shared = self.0.clone();
            match std::thread::Builder::new().name("desk-board-writer".into()).spawn(move || run(&shared)) {
                Ok(_) => st.running = true,
                // Поток не создать — пишем сами, чтобы не потерять изменение.
                Err(e) => {
                    tracing::error!("доска {pid}: поток записи не запустить ({e}), пишу сразу");
                    let board = st.pending.remove(pid).unwrap_or_default();
                    if let Err(e) = store::save(&self.0.data_dir, pid, &board) {
                        tracing::error!("доска {pid}: не записать на диск: {e:#}");
                    }
                }
            }
        }
        self.0.cv.notify_all();
    }

    /// Запись проекта ещё в очереди или идёт.
    pub fn pending(&self, pid: &str) -> bool {
        let st = self.0.lock();
        st.pending.contains_key(pid) || st.writing.as_deref() == Some(pid)
    }

    /// Дождаться записи всей очереди; `false` — не успели за `timeout` (например, диск не пишется).
    pub fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.0.lock();
        while !st.pending.is_empty() || st.writing.is_some() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = self.0.cv.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if !self.flush(DROP_FLUSH) {
            tracing::error!("доски: не все изменения записаны на диск за {} с", DROP_FLUSH.as_secs());
        }
        self.0.lock().closed = true;
        self.0.cv.notify_all();
    }
}

fn run(sh: &Shared) {
    let mut st = sh.lock();
    loop {
        let Some(pid) = st.pending.keys().next().cloned() else {
            if st.closed {
                st.running = false;
                return;
            }
            let (guard, wait) = sh.cv.wait_timeout(st, IDLE).unwrap_or_else(|e| e.into_inner());
            st = guard;
            if wait.timed_out() && st.pending.is_empty() {
                st.running = false;
                return;
            }
            continue;
        };
        let board = st.pending.remove(&pid).unwrap_or_default();
        st.writing = Some(pid.clone());
        drop(st);
        let res = store::save(&sh.data_dir, &pid, &board);
        st = sh.lock();
        st.writing = None;
        sh.cv.notify_all();
        if let Err(e) = res {
            tracing::error!("доска {pid}: не записать на диск: {e:#}; повтор через {} с", RETRY.as_secs());
            // Новее снимка нет — повторить этот.
            st.pending.entry(pid).or_insert(board);
            st = sh.cv.wait_timeout(st, RETRY).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Task;

    fn board(n: usize) -> BoardFile {
        BoardFile { tasks: (0..n).map(|i| Task { id: format!("t{i}"), ..Task::default() }).collect(), ..BoardFile::default() }
    }

    /// Быстрые записи подряд по двум проектам: после `flush` на диске — последние версии,
    /// временных файлов нет; `Drop` тоже дописывает очередь.
    #[test]
    fn last_version_on_disk_after_flush_and_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let w = Writer::new(tmp.path());
        for n in 1..=200 {
            w.submit("a", Arc::new(board(n)));
            w.submit("b", Arc::new(board(n % 7)));
        }
        assert!(w.flush(Duration::from_secs(10)));
        assert!(!w.pending("a") && !w.pending("b"));
        assert_eq!(store::load(tmp.path(), "a").tasks.len(), 200);
        assert_eq!(store::load(tmp.path(), "b").tasks.len(), 200 % 7);
        w.submit("a", Arc::new(board(3)));
        drop(w);
        assert_eq!(store::load(tmp.path(), "a").tasks.len(), 3);
        let left: Vec<_> = std::fs::read_dir(tmp.path().join("boards")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "только файлы досок, без .tmp: {left:?}");
    }
}
