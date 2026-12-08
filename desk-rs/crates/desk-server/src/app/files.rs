//! Вложения чата и картинки, прочитанные моделью.


use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use serde_json::json;

use crate::uploads::{save_attachments, upload_mime, uploads_dir, IncomingAttachment};

use super::{body_json, ok_json, ApiError, ApiResult, AppState};

static SAFE_SEGMENT: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_.-]+$").unwrap());

// Вложения чата: отдаются только из DATA_DIR/uploads, имя без путей.
/// `POST /api/claude/uploads/:pid {attachments}` — сохранить пачку вложений чата (до `MAX_FILES`)
/// без сообщения: так панель отправляет больше файлов, чем влезает в один запрос. Ответ — `{files}`
/// со ссылками; их список уходит в сообщение полем `uploaded`.
async fn claude_upload_save(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> ApiResult {
    #[derive(Deserialize)]
    struct UploadBody {
        attachments: Vec<IncomingAttachment>,
    }
    if !SAFE_SEGMENT.is_match(&pid) || desk.config().project(&pid).is_none() {
        return Err(ApiError::new(404, "Нет такого проекта"));
    }
    let body: UploadBody = body_json(&body)?;
    let saved = save_attachments(&desk.paths.data_dir, &pid, &body.attachments).map_err(ApiError::with_status(400))?;
    ok_json(json!({ "files": saved.iter().map(|a| &a.attachment).collect::<Vec<_>>() }))
}

async fn claude_upload(State(desk): State<AppState>, Path((pid, file)): Path<(String, String)>) -> ApiResult {
    let not_found = || ApiError::new(404, "Нет такого файла");
    // Вложения чата лежат прямо в папке проекта, файлы доски и показанное моделью — в подпапках
    // (`board/<метка>/`, `shared/`): каждая часть пути — без `..`, скрытых имён и разделителей.
    let parts: Vec<&str> = file.split('/').collect();
    let part_ok = |p: &str| !p.is_empty() && !p.starts_with('.') && !p.contains(['\\', '\0']);
    if !SAFE_SEGMENT.is_match(&pid) || !parts.iter().all(|p| part_ok(p)) {
        return Err(not_found());
    }
    let base = desk.paths.data_dir.join("uploads").join(&pid);
    let full = parts.iter().fold(uploads_dir(&desk.paths.data_dir, &pid), |acc, p| acc.join(p));
    // Симлинк наружу не отдаём: настоящий путь — тоже внутри DATA_DIR/uploads/<pid>.
    let real_ok = match (std::fs::canonicalize(&full), std::fs::canonicalize(&base)) {
        (Ok(f), Ok(b)) => f.starts_with(b),
        _ => false,
    };
    if !full.starts_with(&base) || !real_ok || !full.is_file() {
        return Err(not_found());
    }
    let name = parts.last().copied().unwrap_or_default();
    let ext = std::path::Path::new(name).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    serve_file(&full, upload_mime(&ext), &ext).await
}

async fn serve_file(full: &std::path::Path, ctype: &str, ext: &str) -> ApiResult {
    let data = tokio::fs::read(full).await.map_err(anyhow::Error::from)?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, ctype)
        .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_DISPOSITION, if ctype.starts_with("image/") && ext != ".svg" { "inline" } else { "attachment" })
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
        .body(Body::from(data))
        .unwrap())
}

#[derive(Deserialize)]
struct LocalImageQuery {
    path: String,
}

/// `GET /api/claude/local-image?path=` — миниатюра картинки, которую модель прочитала (`Read`):
/// только png, jpg, webp, gif до `MAX_SHARE` (50 МБ) из папок проектов, вложений и `/tmp` (`shared_files::all_roots`).
async fn claude_local_image(State(desk): State<AppState>, Query(q): Query<LocalImageQuery>) -> ApiResult {
    let d = desk.clone();
    let found = tokio::task::spawn_blocking(move || crate::shared_files::local_image(&d, &q.path)).await.map_err(|e| ApiError::new(500, e.to_string()))?;
    let (full, mime) = found.map_err(ApiError::with_status(404))?;
    let data = tokio::fs::read(&full).await.map_err(anyhow::Error::from)?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "private, max-age=60")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
        .body(Body::from(data))
        .unwrap())
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/claude/uploads/{pid}", post(claude_upload_save))
        .route("/api/claude/uploads/{pid}/{*file}", get(claude_upload))
        .route("/api/claude/local-image", get(claude_local_image))
}
