//! Хранилище настроек: библиотека, разрешения проекта, выученные правила.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::{canonical, Entry, DEFAULT_SUGGEST_AFTER, LIVE_PROJECT, LIVE_TOP};

/// Библиотека из хранилища: `(свои записи, скрытые id)`.
pub(super) fn library_of(store: &Value) -> (Vec<Entry>, Vec<String>) {
    let lib = &store[LIVE_TOP];
    let custom = lib["custom"].as_array().into_iter().flatten().filter_map(|v| serde_json::from_value::<Entry>(v.clone()).ok()).collect();
    let hidden = lib["hidden"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    (custom, hidden)
}

/// Разрешения проекта в хранилище.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectPerms {
    pub allow: Vec<String>,
    pub learned: Vec<String>,
    pub suggest_after: u64,
}

impl ProjectPerms {
    pub fn from_entry(p: &Value) -> ProjectPerms {
        let v = &p[LIVE_PROJECT];
        let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
        ProjectPerms { allow: list("allow"), learned: list("learned"), suggest_after: v["suggestAfter"].as_u64().unwrap_or(DEFAULT_SUGGEST_AFTER).min(100) }
    }
}

pub(super) fn store_of(data_dir: &Path) -> Value {
    crate::project_store::read_store(data_dir).unwrap_or_else(|| json!({ "projects": [] }))
}

pub(super) fn project_entry<'a>(store: &'a Value, pid: &str) -> Option<&'a Value> {
    store["projects"].as_array()?.iter().find(|p| p["id"].as_str() == Some(pid))
}

pub fn project_perms(data_dir: &Path, pid: &str) -> ProjectPerms {
    project_entry(&store_of(data_dir), pid).map(ProjectPerms::from_entry).unwrap_or(ProjectPerms { suggest_after: DEFAULT_SUGGEST_AFTER, ..Default::default() })
}

/// Изменить хранилище (запись проекта или библиотеку) и сохранить.
pub fn update_store(data_dir: &Path, f: impl FnOnce(&mut Value) -> Result<(), String>) -> Result<Value, String> {
    let _lock = crate::project_store::store_lock();
    let mut store = crate::project_store::read_store(data_dir).ok_or("Нет хранилища настроек проектов (projects.json)")?;
    f(&mut store)?;
    crate::project_store::save_store(data_dir, &store).map_err(|e| format!("{e:#}"))?;
    Ok(store)
}

pub(super) fn update_project(data_dir: &Path, pid: &str, f: impl FnOnce(&mut Map<String, Value>)) -> Result<Value, String> {
    update_store(data_dir, |s| {
        let list = s["projects"].as_array_mut().ok_or("Хранилище повреждено")?;
        let entry = list.iter_mut().find(|p| p["id"].as_str() == Some(pid)).ok_or(format!("Нет проекта «{pid}»"))?;
        if !entry[LIVE_PROJECT].is_object() {
            entry[LIVE_PROJECT] = json!({});
        }
        f(entry[LIVE_PROJECT].as_object_mut().expect("объект"));
        Ok(())
    })
}

/// Выученное правило — в разрешения проекта.
pub fn add_learned(data_dir: &Path, pid: &str, pattern: &str) -> Result<(), String> {
    let pat = canonical(pattern);
    update_project(data_dir, pid, |o| {
        let mut list: Vec<Value> = o.get("learned").and_then(Value::as_array).cloned().unwrap_or_default();
        if !list.iter().any(|v| v.as_str() == Some(&pat)) {
            list.push(json!(pat));
        }
        o.insert("learned".into(), Value::Array(list));
    })
    .map(|_| ())
}
