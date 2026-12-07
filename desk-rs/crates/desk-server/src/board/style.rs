//! Стиль общения куратора и агентов задач с владельцем («кратко и по делу», «на ты»…) — свободный
//! текст в системный промпт. Хранилище `projects.json`, читается на лету при запуске сессии:
//! - запись проекта `communicationStyle: { "curator": "…", "agents": "…" }`;
//! - верхний уровень хранилища `communicationStyle` с теми же ключами — общий для всех проектов.
//!
//! Куратор: свой стиль проекта, иначе общий. Агенты задач: стиль агентов проекта, иначе стиль
//! куратора проекта, иначе общий стиль агентов, иначе общий стиль куратора. Пусто — строки в
//! промпте нет (поведение как раньше).

use axum::body::Bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

/// Ключ записи проекта и верхнего уровня хранилища.
pub const LIVE_KEY: &str = "communicationStyle";
/// Длиннее не принимаем: стиль — пара фраз, а не второй набор инструкций.
pub const MAX_LEN: usize = 2000;

/// Стиль из узла `{ curator, agents }` (пустые строки — нет).
fn field(node: &Value, key: &str) -> Option<String> {
    node[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Действующие стили: `(куратор, агенты)`; пустая строка — стиль не задан.
pub fn resolve(project: &Value, global: &Value) -> (String, String) {
    let curator = field(project, "curator").or_else(|| field(global, "curator")).unwrap_or_default();
    let agents = field(project, "agents")
        .or_else(|| field(project, "curator"))
        .or_else(|| field(global, "agents"))
        .or_else(|| field(global, "curator"))
        .unwrap_or_default();
    (curator, agents)
}

/// Стили проекта по хранилищу (нет хранилища или проекта — общий стиль или пусто).
pub fn get(desk: &Desk, pid: &str) -> (String, String) {
    let Some(store) = crate::project_store::store_shared(&desk.paths.data_dir) else { return Default::default() };
    let project = store["projects"].as_array().and_then(|l| l.iter().find(|p| p["id"].as_str() == Some(pid))).map(|p| p[LIVE_KEY].clone()).unwrap_or(Value::Null);
    resolve(&project, &store[LIVE_KEY])
}

/// Абзац системного промпта; пустой стиль — пустая строка.
pub fn prompt_line(style: &str) -> String {
    let style = style.trim();
    if style.is_empty() {
        return String::new();
    }
    format!(
        "\nCommunication style with the owner (set by the owner; applies to replies, reports and questions the owner reads): {style}\nIt does not override the language rule, the markers the panel parses (ИТОГ, РАЗМЕР, ПРОГРЕСС, touches) or the project rules."
    )
}

/// Узел `{ curator, agents }` из тела запроса: строки обрезаются, пустые — убираются; `None` — узла нет.
fn clean(v: &Value) -> Result<Option<Value>, String> {
    let Some(o) = v.as_object() else { return if v.is_null() { Ok(None) } else { Err("Нужен объект { curator, agents }".into()) } };
    let mut out = serde_json::Map::new();
    for k in ["curator", "agents"] {
        match &o.get(k).cloned().unwrap_or(Value::Null) {
            Value::Null => {}
            Value::String(s) if s.chars().count() > MAX_LEN => return Err(format!("Стиль длиннее {MAX_LEN} символов")),
            Value::String(s) if !s.trim().is_empty() => {
                out.insert(k.into(), json!(s.trim()));
            }
            Value::String(_) => {}
            _ => return Err(format!("{k}: нужна строка")),
        }
    }
    Ok((!out.is_empty()).then_some(Value::Object(out)))
}

/// Записать общий стиль на верхний уровень хранилища (стиль проекта пишет `PUT /api/settings/projects/:pid`).
pub fn save_global(data_dir: &std::path::Path, v: &Value) -> Result<Value, String> {
    let node = clean(v)?;
    super::permit_library::update_store(data_dir, |s| {
        let top = s.as_object_mut().ok_or("Хранилище повреждено")?;
        match node {
            Some(n) => top.insert(LIVE_KEY.into(), n),
            None => top.remove(LIVE_KEY),
        };
        Ok(())
    })
}

/// `POST /api/settings/style` — общий стиль `{ curator?, agents? }` (пусто — убрать). Действует на новые сессии.
async fn route_global(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let store = save_global(&desk.paths.data_dir, &b).map_err(|e| ApiError::new(400, e))?;
    tracing::info!("общий стиль общения сохранён");
    Ok(Json(crate::project_store::view(&desk, &store)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/settings/style", post(route_global))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_inherit_curator_and_project_beats_global() {
        assert_eq!(resolve(&Value::Null, &Value::Null), (String::new(), String::new()));
        assert_eq!(resolve(&json!({ "curator": " кратко " }), &Value::Null), ("кратко".into(), "кратко".into()), "агентам — как куратору");
        assert_eq!(resolve(&json!({ "curator": "кратко", "agents": "подробно" }), &Value::Null), ("кратко".into(), "подробно".into()));
        let global = json!({ "curator": "на ты", "agents": "сухо" });
        assert_eq!(resolve(&Value::Null, &global), ("на ты".into(), "сухо".into()));
        assert_eq!(resolve(&json!({ "curator": "кратко" }), &global), ("кратко".into(), "кратко".into()), "проект важнее общего");
        assert_eq!(resolve(&json!({ "agents": "  " }), &json!({ "curator": "на ты" })), ("на ты".into(), "на ты".into()));
    }

    #[test]
    fn save_cleans_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("projects.json"), json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega" }] }).to_string()).unwrap();
        let s = save_global(dir.path(), &json!({ "curator": " кратко ", "agents": "" })).unwrap();
        assert_eq!(s[LIVE_KEY], json!({ "curator": "кратко" }));
        assert_eq!(s["projects"][0]["id"], "mega", "проекты на месте");
        let s = save_global(dir.path(), &json!({ "curator": "", "agents": null })).unwrap();
        assert!(s.get(LIVE_KEY).is_none(), "пусто — ключ убран");
        assert!(save_global(dir.path(), &json!({ "curator": 1 })).is_err());
        assert!(save_global(dir.path(), &json!({ "curator": "x".repeat(MAX_LEN + 1) })).is_err());
    }
}
