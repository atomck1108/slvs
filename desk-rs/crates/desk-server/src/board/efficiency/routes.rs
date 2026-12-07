//! Маршруты «Статистики» экономии вызовов.

use std::collections::HashMap;

use axum::extract::{Path as AxPath, Query, State};
use axum::response::{IntoResponse, Response as HttpResponse};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

use super::nudge::enabled;
use super::summary::{analyze_sessions, apply_factors, real_factors, route, task_sessions, Sess};
use super::super::prices::CostSettings;
use super::{Analysis, Stats, BIG_OUTPUT_CHARS, NO_PARALLEL_MIN, REPEAT_WINDOW, SERIAL_MIN, WHOLE_READ_CHARS};

fn since_iso(days: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::days(days)).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Сводка как JSON-объект с добавленным полем `key`.
fn row(stats: &Stats, key: &str, value: &str) -> Value {
    let mut x = serde_json::to_value(stats).unwrap_or_default();
    x[key] = json!(value);
    x
}

fn models_list(a: &Analysis) -> Vec<Value> {
    let mut v: Vec<Value> = a.models.iter().map(|(m, s)| row(s, "model", m)).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x["calls"].as_u64().unwrap_or(0)));
    v
}

fn providers_list(a: &Analysis) -> Vec<Value> {
    a.providers().iter().map(|(p, s)| row(s, "provider", p)).collect()
}

/// Разбор сессий с поправками на настоящую стоимость.
fn analyze_adjusted(sessions: &[Sess], since: &str, prices: &CostSettings, factors: &HashMap<String, f64>) -> Analysis {
    let mut a = analyze_sessions(sessions, since, Some(prices));
    apply_factors(&mut a, factors);
    a
}

fn thresholds() -> Value {
    json!({ "noParallelMin": NO_PARALLEL_MIN, "serialMin": SERIAL_MIN, "repeatWindow": REPEAT_WINDOW, "bigOutputChars": BIG_OUTPUT_CHARS, "wholeReadChars": WHOLE_READ_CHARS })
}

fn need_board(desk: &Desk, pid: &str) -> Result<(), ApiError> {
    if super::super::native(&desk.config(), pid) { Ok(()) } else { Err(ApiError::new(404, "У проекта нет своей доски")) }
}

/// `GET /api/p/:pid/board/efficiency?days=7` — по проекту, моделям, задачам и куратору.
async fn project_route(State(desk): State<AppState>, AxPath(pid): AxPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<HttpResponse, ApiError> {
    need_board(&desk, &pid)?;
    let days: i64 = q.get("days").and_then(|d| d.parse().ok()).unwrap_or(7);
    let board = desk.board.get(&pid);
    let tasks: Vec<(super::super::store::Task, Vec<Sess>)> = board.tasks.iter().map(|t| (t.clone(), task_sessions(&desk, &pid, t))).collect();
    let mut curator: Vec<Sess> = Vec::new();
    let croute = route(board.curator.model.as_deref());
    for sdk in board.curator.sdk_session_id.iter().chain(&board.curator.retired) {
        curator.push((sdk.clone(), desk.claude().find_stored_session(sdk).and_then(|s| s.cwd), croute.clone()));
    }
    let enabled = enabled(&desk, &pid);
    let prices = desk.board.metrics.cost();
    let factors = real_factors(&desk.board.metrics.snapshot(&pid), &prices);
    let v = tokio::task::spawn_blocking(move || {
        let since = since_iso(days);
        let mut total = Analysis::default();
        let mut rows = Vec::new();
        for (t, sessions) in &tasks {
            let a = analyze_adjusted(sessions, &since, &prices, &factors);
            if a.total.responses == 0 {
                continue;
            }
            total.merge(&a);
            let mut x = serde_json::to_value(&a.total).unwrap_or_default();
            x["task"] = json!(t.id);
            x["number"] = json!(t.number);
            x["title"] = json!(t.title);
            rows.push(x);
        }
        let cur = analyze_adjusted(&curator, &since, &prices, &factors);
        total.merge(&cur);
        rows.sort_by_key(|x| std::cmp::Reverse(x["wasted"].as_u64().unwrap_or(0)));
        rows.truncate(30);
        json!({
            "days": days, "nudges": enabled, "total": total.total, "models": models_list(&total), "providers": providers_list(&total), "tasks": rows,
            "curator": (cur.total.responses > 0).then_some(&cur.total), "examples": total.examples, "thresholds": thresholds(),
        })
    })
    .await
    .map_err(|e| ApiError::new(500, format!("{e}")))?;
    Ok(Json(v).into_response())
}

/// `GET /api/p/:pid/board/tasks/:id/efficiency` — за всё время задачи.
async fn task_route(State(desk): State<AppState>, AxPath((pid, id)): AxPath<(String, String)>) -> Result<HttpResponse, ApiError> {
    need_board(&desk, &pid)?;
    let t = desk.board.task(&pid, &id).map_err(|e| ApiError::new(404, format!("{e}")))?;
    let sessions = task_sessions(&desk, &pid, &t);
    let prices = desk.board.metrics.cost();
    let factors = real_factors(&desk.board.metrics.snapshot(&pid), &prices);
    let a = tokio::task::spawn_blocking(move || analyze_adjusted(&sessions, "", &prices, &factors))
    .await
    .map_err(|e| ApiError::new(500, format!("{e}")))?;
    let log: Vec<&super::super::store::HistoryEntry> = t.history.iter().filter(|h| h.kind == "efficiency").collect();
    Ok(Json(json!({ "total": a.total, "models": models_list(&a), "providers": providers_list(&a), "examples": a.examples, "nudges": log, "thresholds": thresholds() })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/efficiency", get(project_route)).route("/api/p/{pid}/board/tasks/{id}/efficiency", get(task_route))
}
