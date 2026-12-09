//! Критерии готовности в промптах, поля для фронта, подсказки проверок, HTTP-маршруты ворот.

use super::*;

// ---------- критерии готовности в промптах ----------

/// Добавка к сообщению фазы: Planning пересказывает и уточняет критерии, Review сверяется с ними.
pub fn phase_note(phase: &str, t: &Task) -> Option<String> {
    let a = t.acceptance.trim();
    match (phase, a.is_empty()) {
        // Сами критерии — в системном промпте задачи (`prompts::task_head`): здесь не повторяются.
        ("planning", false) => Some("Where an acceptance criterion of the task is vague or not verifiable, refine it in the plan, item by item: the review before merge checks the work against them.".into()),
        ("planning", true) => Some("The task has no acceptance criteria: state them in the plan — «готово, когда…», verifiable, item by item.".into()),
        ("review", false) => Some(format!("Check the work against each acceptance criterion (met / not met and why):\n{a}")),
        ("review", true) => Some("Check the work against the acceptance criteria from your plan («готово, когда…»).".into()),
        _ => None,
    }
}

// ---------- доска и страница задачи ----------

/// Поля задачи для фронта (`GET /board`).
pub fn annotate(tv: &mut Value, t: &Task) {
    tv["acceptance"] = json!(t.acceptance);
    tv["returns"] = json!(t.returns);
    tv["retryModel"] = json!(t.retry_model);
    tv["quality"] = json!(t.quality);
}

fn task_quality_json(t: &Task) -> Value {
    json!({ "id": t.id, "acceptance": t.acceptance, "returns": t.returns, "retryModel": t.retry_model, "quality": t.quality })
}

fn bad(e: anyhow::Error) -> ApiError {
    ApiError::new(400, format!("{e:#}"))
}

/// `GET /api/p/:pid/board/tasks/:id/quality`
async fn route_task(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, String)>) -> Result<Response, ApiError> {
    let t = desk.board.task(&pid, &id).map_err(|e| ApiError::new(404, format!("{e:#}")))?;
    Ok(Json(task_quality_json(&t)).into_response())
}

/// `POST /api/p/:pid/board/tasks/:id/acceptance {acceptance}` — владелец правит критерии готовности.
async fn route_acceptance(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, String)>, body: Bytes) -> Result<Response, ApiError> {
    let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let text = v["acceptance"].as_str().unwrap_or("").trim().to_string();
    if text.chars().count() > 8000 {
        return Err(ApiError::new(400, "Критерии длиннее 8000 знаков"));
    }
    let t = desk.board.update_task(&pid, &id, |t| {
        t.acceptance = text.clone();
        t.clone()
    });
    let t = t.map_err(bad)?;
    desk.board.log(&pid, &id, "owner", &format!("критерии готовности: {}", if text.is_empty() { "убраны".into() } else { store::clip(&text, 300) }));
    changed(&desk, &pid);
    Ok(Json(task_quality_json(&t)).into_response())
}

/// Подсказка проверки для страницы настроек (не включается сама).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub name: String,
    pub command: String,
    pub timeout: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_if: Option<String>,
    pub why: String,
}

/// Проверки по файлам репозитория: Cargo, package.json, Godot — в корне и на уровень ниже.
pub fn suggest(repo: &Path) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let mut dirs: Vec<(String, PathBuf)> = vec![(String::new(), repo.to_path_buf())];
    if let Ok(rd) = std::fs::read_dir(repo) {
        let mut subs: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .filter(|(n, _)| !n.starts_with('.') && !matches!(n.as_str(), "node_modules" | "target" | "dist" | "build"))
            .collect();
        subs.sort();
        dirs.extend(subs);
    }
    for (rel, dir) in dirs {
        let cd = if rel.is_empty() { String::new() } else { format!("cd {rel} && ") };
        let only = (!rel.is_empty()).then(|| format!("{rel}/**"));
        let at = if rel.is_empty() { "в корне".to_string() } else { format!("в {rel}/") };
        if dir.join("Cargo.toml").exists() {
            out.push(Suggestion { name: format!("cargo test{}", if rel.is_empty() { String::new() } else { format!(" ({rel})") }), command: format!("{cd}cargo test --workspace -q"), timeout: 1800, only_if: only.clone(), why: format!("Cargo.toml {at}") });
            out.push(Suggestion { name: format!("clippy{}", if rel.is_empty() { String::new() } else { format!(" ({rel})") }), command: format!("{cd}cargo clippy --all-targets -q -- -D warnings"), timeout: 1800, only_if: only.clone(), why: format!("Cargo.toml {at}") });
        }
        if let Some(pkg) = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            let runner = if dir.join("yarn.lock").exists() {
                "yarn"
            } else if dir.join("pnpm-lock.yaml").exists() {
                "pnpm"
            } else {
                "npm run"
            };
            for script in ["typecheck", "lint", "test", "build"] {
                if pkg["scripts"][script].is_string() {
                    let cmd = if runner == "npm run" && script == "test" { "npm test".to_string() } else { format!("{runner} {script}") };
                    out.push(Suggestion { name: format!("{script}{}", if rel.is_empty() { String::new() } else { format!(" ({rel})") }), command: format!("{cd}{cmd}"), timeout: 900, only_if: only.clone(), why: format!("package.json {at}: scripts.{script}") });
                }
            }
        }
        if dir.join("project.godot").exists() {
            out.push(Suggestion { name: "Godot: импорт".into(), command: format!("{cd}godot --headless --path . --import"), timeout: 900, only_if: only.clone(), why: format!("project.godot {at}") });
            for test in ["tests/smoke_test.tscn", "tests/menu_test.tscn"] {
                if dir.join(test).exists() {
                    out.push(Suggestion { name: format!("Godot: {test}"), command: format!("{cd}godot --headless --path . res://{test}"), timeout: 900, only_if: only.clone(), why: format!("{test} {at}") });
                }
            }
        }
    }
    out
}

/// `GET /api/p/:pid/board/quality/suggest` — подсказки проверок по репозиториям проекта и строки из CLAUDE.md.
async fn route_suggest(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let Some(ctx) = super::super::project_ctx(&desk.config(), &pid) else {
        return Ok(Json(json!({ "suggestions": [], "claudeMd": [], "connected": false })).into_response());
    };
    let mut all = Vec::new();
    let mut hints = Vec::new();
    for (name, path) in &ctx.repos {
        for mut s in suggest(Path::new(path)) {
            if ctx.repos.len() > 1 {
                s.why = format!("{name}: {}", s.why);
            }
            all.push(s);
        }
        hints.extend(super::super::prompts::project_checks(Path::new(path)));
    }
    Ok(Json(json!({ "suggestions": all, "claudeMd": hints, "connected": true })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/quality/suggest", get(route_suggest))
        .route("/api/p/{pid}/board/tasks/{id}/quality", get(route_task))
        .route("/api/p/{pid}/board/tasks/{id}/acceptance", post(route_acceptance))
}
