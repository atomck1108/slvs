//! Нестабильные проверки ворот качества: упала, а перезапуск на том же коммите прошёл
//! (`quality/`, `flakyRetries`). Счётчик по имени проверки у проекта — `DATA_DIR/board/flaky-checks.json`;
//! страница настроек показывает его рядом с проверкой и предлагает починить тест.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FlakyStat {
    pub count: u64,
    pub last_at: String,
    /// Задача последнего случая.
    pub last_task: String,
}

type Stats = BTreeMap<String, BTreeMap<String, FlakyStat>>;

static LOCK: Mutex<()> = Mutex::new(());

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("flaky-checks.json")
}

fn read(path: &Path) -> Stats {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn update<R>(data_dir: &Path, f: impl FnOnce(&mut Stats) -> R) -> R {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = file(data_dir);
    let mut s = read(&path);
    let r = f(&mut s);
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::create_dir_all(data_dir);
        if let Err(e) = std::fs::write(&path, t) {
            tracing::warn!("не записать {}: {e}", path.display());
        }
    }
    r
}

/// Проверка `name` проекта прошла только с повтора.
pub fn record(desk: &Desk, pid: &str, task: &str, name: &str) -> u64 {
    update(desk.board.data_dir(), |s| {
        let st = s.entry(pid.to_string()).or_default().entry(name.to_string()).or_default();
        st.count += 1;
        st.last_at = super::store::now();
        st.last_task = task.to_string();
        st.count
    })
}

/// Счётчики проекта: имя проверки → статистика.
pub fn of_project(desk: &Desk, pid: &str) -> BTreeMap<String, FlakyStat> {
    read(&file(desk.board.data_dir())).remove(pid).unwrap_or_default()
}

/// Владелец починил тест: счётчик проверки обнуляется.
pub fn reset(desk: &Desk, pid: &str, name: &str) -> bool {
    update(desk.board.data_dir(), |s| s.get_mut(pid).and_then(|m| m.remove(name)).is_some())
}

/// `GET /api/p/:pid/board/quality/flaky` — `{ checks: { имя: { count, lastAt, lastTask } } }`.
async fn route_list(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Response {
    Json(json!({ "checks": of_project(&desk, &pid) })).into_response()
}

/// `POST /api/p/:pid/board/quality/flaky/reset {name}` — тест починен, счётчик с нуля.
async fn route_reset(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, body: Bytes) -> Result<Response, ApiError> {
    let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let name = v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ApiError::new(400, "Нужно {name}"))?;
    let removed = reset(&desk, &pid, name);
    Ok(Json(json!({ "ok": true, "removed": removed, "checks": of_project(&desk, &pid) })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/quality/flaky", get(route_list)).route("/api/p/{pid}/board/quality/flaky/reset", post(route_reset))
}
