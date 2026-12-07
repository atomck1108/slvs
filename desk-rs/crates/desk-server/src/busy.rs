//! Нагрузка на панель в моменте: сколько агентов и кураторов сейчас обрабатывают ход
//! (`GET /api/claude/busy`). Считается по живым сессиям, без запросов к моделям.

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

use crate::app::{ApiError, AppState};
use crate::claude_api::{SessionState, SessionStatus, TaskFilter};

/// Занятые сессии одного проекта.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyProject {
    pub project_id: String,
    pub name: String,
    /// Агенты задач (чаты задач доски и Redmine).
    pub agents: usize,
    /// Кураторы и чаты проекта без задачи.
    pub curators: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Busy {
    pub total: usize,
    pub projects: Vec<BusyProject>,
}

/// Ход в обработке: процесс поднимается или модель отвечает. Ожидание разрешения (`waiting`) —
/// пауза на владельце, нагрузки нет.
fn busy(s: &SessionState) -> bool {
    matches!(s.status, SessionStatus::Running | SessionStatus::Starting)
}

/// Куратор — координатор проекта или чат проекта без задачи; остальное — агенты задач.
fn is_curator(s: &SessionState) -> bool {
    s.coordinator || s.task_key.is_none()
}

/// Сводка по проектам: порядок — по первому появлению, имя — из `name_of` (иначе id).
pub fn count(sessions: &[SessionState], name_of: impl Fn(&str) -> Option<String>) -> Busy {
    let mut projects: Vec<BusyProject> = Vec::new();
    for s in sessions.iter().filter(|s| busy(s)) {
        let i = match projects.iter().position(|p| p.project_id == s.project_id) {
            Some(i) => i,
            None => {
                let name = name_of(&s.project_id).unwrap_or_else(|| s.project_id.clone());
                projects.push(BusyProject { project_id: s.project_id.clone(), name, agents: 0, curators: 0 });
                projects.len() - 1
            }
        };
        if is_curator(s) {
            projects[i].curators += 1;
        } else {
            projects[i].agents += 1;
        }
    }
    Busy { total: projects.iter().map(|p| p.agents + p.curators).sum(), projects }
}

/// `GET /api/claude/busy`.
pub async fn route(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let sessions = desk.claude().active_sessions(None, TaskFilter::Any);
    let out = count(&sessions, |id| desk.config().project(id).map(|p| p.name.clone()));
    Ok(Json(out).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(project: &str, task: Option<&str>, coordinator: bool, status: SessionStatus) -> SessionState {
        let mut s: SessionState = serde_json::from_value(serde_json::json!({
            "id": "x", "sdkSessionId": null, "projectId": project, "taskKey": task, "coordinator": coordinator,
            "title": "", "status": "idle", "permissionMode": null, "model": null, "cwd": "", "costUsd": 0.0,
            "createdAt": "", "mcp": [], "error": null
        }))
        .unwrap();
        s.status = status;
        s
    }

    #[test]
    fn counts_only_turns_in_progress_by_project_and_kind() {
        let list = [
            session("slvs", None, true, SessionStatus::Running),
            session("slvs", Some("board:1"), false, SessionStatus::Running),
            session("slvs", Some("board:2"), false, SessionStatus::Starting),
            session("slvs", Some("board:3"), false, SessionStatus::Idle),
            session("slvs", Some("board:4"), false, SessionStatus::Waiting),
            session("acme", None, false, SessionStatus::Running),
            session("gears", None, true, SessionStatus::Closed),
        ];
        let b = count(&list, |id| (id == "slvs").then(|| "S.L.V.S.".to_string()));
        assert_eq!(b.total, 4);
        assert_eq!(
            b.projects,
            vec![
                BusyProject { project_id: "slvs".into(), name: "S.L.V.S.".into(), agents: 2, curators: 1 },
                BusyProject { project_id: "acme".into(), name: "acme".into(), agents: 0, curators: 1 },
            ]
        );
    }

}
