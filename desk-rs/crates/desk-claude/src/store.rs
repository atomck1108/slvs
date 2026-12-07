//! Какие сессии Claude Code открывались из панели: `DATA_DIR/sessions.json` (формат `claude-store.ts`,
//! общий с TS-приложением). Файл перечитывается перед каждой записью, чужие правки не теряются.
//! Конец хода ([`SessionStore::touch`]) файл не трогает: время копится в памяти и уходит в файл
//! со следующей записью или [`SessionStore::flush`] (раз в полминуты, при остановке).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::types::StoredSession;
use crate::util::{now_iso, write_json_pretty};

/// Запись без меток времени (`Omit<StoredSession, 'createdAt' | 'lastActiveAt'>`).
#[derive(Debug, Clone, PartialEq)]
pub struct NewStoredSession {
    pub sdk_session_id: String,
    pub project_id: String,
    pub task_key: Option<String>,
    pub cwd: Option<String>,
    pub coordinator: Option<bool>,
    pub title: String,
}

pub struct SessionStore {
    path: PathBuf,
    sessions: Mutex<Vec<StoredSession>>,
    /// `lastActiveAt` с концов ходов, ещё не записанные в файл (блокируется после `sessions`).
    touched: Mutex<HashMap<String, String>>,
}

/// Разбор файла: записи, которые не читаются, пропускаются.
fn parse(text: &str) -> Vec<StoredSession> {
    let Ok(Value::Array(raw)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    raw.into_iter().filter_map(|v| serde_json::from_value::<StoredSession>(crate::ext::upgrade_session(v)).ok()).collect()
}

impl SessionStore {
    pub fn new(path: PathBuf) -> Self {
        let sessions = Self::load(&path);
        Self { path, sessions: Mutex::new(sessions), touched: Mutex::default() }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    fn load(path: &PathBuf) -> Vec<StoredSession> {
        std::fs::read_to_string(path).map(|t| parse(&t)).unwrap_or_default()
    }

    /// Время концов ходов поверх записей (более позднее из двух).
    fn apply_touched(sessions: &mut [StoredSession], touched: &HashMap<String, String>) {
        for s in sessions.iter_mut() {
            if let Some(at) = touched.get(&s.sdk_session_id).filter(|at| **at > s.last_active_at) {
                s.last_active_at = at.clone();
            }
        }
    }

    fn update(&self, f: impl FnOnce(&mut Vec<StoredSession>)) {
        let mut sessions = self.sessions.lock().unwrap();
        let touched = std::mem::take(&mut *self.touched.lock().unwrap());
        if self.path.exists() {
            *sessions = Self::load(&self.path);
        }
        Self::apply_touched(&mut sessions, &touched);
        f(&mut sessions);
        if let Err(e) = write_json_pretty(&self.path, &*sessions) {
            tracing::warn!("не записать {}: {e:#}", self.path.display());
        }
    }

    pub fn remember(&self, entry: NewStoredSession) {
        let now = now_iso();
        self.update(|sessions| {
            if let Some(existing) = sessions.iter_mut().find(|s| s.sdk_session_id == entry.sdk_session_id) {
                existing.last_active_at = now;
            } else {
                sessions.insert(
                    0,
                    StoredSession {
                        sdk_session_id: entry.sdk_session_id,
                        project_id: entry.project_id,
                        task_key: entry.task_key,
                        cwd: entry.cwd,
                        coordinator: entry.coordinator,
                        title: entry.title,
                        created_at: now.clone(),
                        last_active_at: now,
                        extra: Map::new(),
                    },
                );
            }
        });
    }

    /// Конец хода: `lastActiveAt` = сейчас. Только в памяти — в файл уйдёт с [`Self::flush`] или
    /// следующей записью.
    pub fn touch(&self, sdk_session_id: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(existing) = sessions.iter_mut().find(|s| s.sdk_session_id == sdk_session_id) else { return };
        let now = now_iso();
        existing.last_active_at = now.clone();
        self.touched.lock().unwrap().insert(sdk_session_id.to_string(), now);
    }

    /// Записать накопленные [`Self::touch`] в файл (перечитав его). Нечего — без чтения и записи.
    pub fn flush(&self) {
        if self.touched.lock().unwrap().is_empty() {
            return;
        }
        self.update(|_| {});
    }

    /// Убрать записи `ids` из файла и вернуть их целиком (с чужими полями) — для «Отменить».
    pub fn take(&self, ids: &[String]) -> Vec<StoredSession> {
        let mut taken = Vec::new();
        self.update(|sessions| {
            let (out, keep): (Vec<_>, Vec<_>) = std::mem::take(sessions).into_iter().partition(|s| ids.contains(&s.sdk_session_id));
            *sessions = keep;
            taken = out;
        });
        taken
    }

    /// Вернуть записи, убранные [`Self::take`] (кроме тех, что за это время появились снова).
    pub fn restore(&self, entries: Vec<StoredSession>) {
        if entries.is_empty() {
            return;
        }
        self.update(|sessions| {
            for e in entries {
                if !sessions.iter().any(|s| s.sdk_session_id == e.sdk_session_id) {
                    sessions.push(e);
                }
            }
            sessions.sort_by(|a, b| b.last_active_at.cmp(&a.last_active_at));
        });
    }

    /// Все записи, свежие сверху.
    pub fn all(&self) -> Vec<StoredSession> {
        let mut out = self.sessions.lock().unwrap().clone();
        out.sort_by(|a, b| b.last_active_at.cmp(&a.last_active_at));
        out
    }

    pub fn find(&self, sdk_session_id: &str) -> Option<StoredSession> {
        self.sessions.lock().unwrap().iter().find(|s| s.sdk_session_id == sdk_session_id).cloned()
    }

    /// Сессии проекта и задачи, свежие сверху.
    pub fn list(&self, project_id: &str, task_key: Option<&str>) -> Vec<StoredSession> {
        let mut out: Vec<StoredSession> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.project_id == project_id && s.task_key.as_deref() == task_key)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.last_active_at.cmp(&a.last_active_at));
        out
    }

    pub fn count(&self, project_id: &str, task_key: &str) -> usize {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.project_id == project_id && s.task_key.as_deref() == Some(task_key))
            .count()
    }

    /// Перечитать файл (его могла поменять TS-панель).
    pub fn reload(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        *sessions = Self::load(&self.path);
        Self::apply_touched(&mut sessions, &self.touched.lock().unwrap());
    }
}

impl Drop for SessionStore {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_keeps_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.json");
        // Файл, который пишет TS: записи с проектом, одна — с лишним полем.
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json!([
                { "sdkSessionId": "a", "projectId": "acme", "taskKey": "42", "title": "#42", "createdAt": "2026-01-01T00:00:00.000Z", "lastActiveAt": "2026-01-02T00:00:00.000Z" },
                { "sdkSessionId": "b", "projectId": "acme", "taskKey": null, "title": "Чат проекта", "createdAt": "2026-01-01T00:00:00.000Z", "lastActiveAt": "2026-01-03T00:00:00.000Z" },
                { "sdkSessionId": "c", "projectId": "gearsmiths", "taskKey": "issue:12", "cwd": "/w/m", "coordinator": true, "title": "M", "createdAt": "2026-01-01T00:00:00.000Z", "lastActiveAt": "2026-01-04T00:00:00.000Z", "future": 1 }
            ]))
            .unwrap(),
        )
        .unwrap();
        let store = SessionStore::new(path.clone());
        let a = store.find("a").unwrap();
        assert_eq!((a.project_id.as_str(), a.task_key.as_deref()), ("acme", Some("42")));
        assert_eq!(store.find("b").unwrap().task_key, None);
        assert_eq!(store.list("acme", None).len(), 1);
        assert_eq!(store.list("gearsmiths", Some("issue:12"))[0].cwd.as_deref(), Some("/w/m"));
        assert_eq!(store.count("acme", "42"), 1);

        store.remember(NewStoredSession {
            sdk_session_id: "d".into(),
            project_id: "acme".into(),
            task_key: None,
            cwd: Some("/w".into()),
            coordinator: None,
            title: "new".into(),
        });
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let arr = raw.as_array().unwrap();
        assert_eq!(arr[0]["sdkSessionId"], "d");
        assert_eq!(arr[0]["taskKey"], Value::Null);
        assert!(arr[0].get("coordinator").is_none());
        assert_eq!(arr[1], json!({ "sdkSessionId": "a", "projectId": "acme", "taskKey": "42", "title": "#42", "createdAt": "2026-01-01T00:00:00.000Z", "lastActiveAt": "2026-01-02T00:00:00.000Z" }));
        assert_eq!(arr[3]["future"], 1);
        // Свежие сверху.
        assert_eq!(store.list("acme", None).iter().map(|s| s.sdk_session_id.as_str()).collect::<Vec<_>>(), vec!["d", "b"]);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let before = std::fs::read_to_string(&path).unwrap();
        store.touch("b");
        assert_eq!(store.list("acme", None)[0].sdk_session_id, "b");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "конец хода файл не трогает");
        // Чужая правка до сброса не теряется, время хода ложится поверх.
        let mut raw: Vec<Value> = serde_json::from_str(&before).unwrap();
        raw[0]["title"] = json!("переименовано");
        std::fs::write(&path, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
        store.flush();
        let raw: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw[0]["title"], "переименовано");
        let b = raw.iter().find(|v| v["sdkSessionId"] == "b").unwrap();
        assert_eq!(b["lastActiveAt"].as_str(), Some(store.find("b").unwrap().last_active_at.as_str()));
        assert!(b["lastActiveAt"].as_str().unwrap() > "2026-01-03T00:00:00.000Z");
        assert!(store.take(&["b".to_string()]).len() == 1 && store.find("b").is_none());

        // Убрать и вернуть: запись восстанавливается целиком, с чужими полями.
        let taken = store.take(&["c".to_string(), "nope".to_string()]);
        assert_eq!(taken.len(), 1);
        assert!(store.find("c").is_none());
        assert_eq!(store.all().len(), 2);
        store.restore(taken);
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let c = raw.as_array().unwrap().iter().find(|v| v["sdkSessionId"] == "c").unwrap().clone();
        assert_eq!(c["future"], 1);
        assert_eq!(c["createdAt"], "2026-01-01T00:00:00.000Z");
    }
}
