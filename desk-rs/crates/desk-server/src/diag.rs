//! Журналы и зависшие ответы: журнал сессии, очередь сообщений, «сменить модель и повторить»,
//! ошибки CLIProxy за ход; для вложений — локальный файл по пути и системный буфер обмена
//! (два последних — только с 127.0.0.1, не с телефона).

use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::{ApiError, AppState, Remote};
use crate::clipboard::{self, ClipboardContent};
use crate::cliproxy::{cliproxy_target, management_key};

type ApiResult = Result<Response, ApiError>;

/// Предел файла, который панель читает с диска или из буфера обмена (как у вложений).
pub const MAX_LOCAL_FILE: u64 = crate::uploads::MAX_FILE as u64;

/// «Картинка в буфере больше 50 МБ».
pub fn clipboard_too_big() -> String {
    format!("Картинка в буфере больше {} МБ", MAX_LOCAL_FILE / 1024 / 1024)
}
/// Хвост журнала по умолчанию и предел.
const TAIL_DEFAULT: u64 = 64 * 1024;
const TAIL_MAX: u64 = 2 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/claude/sessions/{id}/log", get(session_log))
        .route("/api/claude/sessions/{id}/log/open", post(session_log_open))
        .route("/api/claude/sessions/{id}/queue/{item}", delete(queue_remove))
        .route("/api/claude/sessions/{id}/queue/{item}/send", post(queue_send))
        .route("/api/claude/sessions/{id}/retry", post(retry))
        .route("/api/claude/sessions/{id}/upstream", get(upstream))
        .route("/api/local-file", post(local_file))
        .route("/api/local-clipboard", post(local_clipboard))
}

pub fn sessions_log_dir(data_dir: &FsPath) -> PathBuf {
    crate::daylog::logs_dir(data_dir).join("sessions")
}

fn local_only(remote: &Remote) -> Result<(), ApiError> {
    if remote.0 {
        return Err(ApiError::new(403, "Только на этом компьютере"));
    }
    Ok(())
}

// ---------- журнал сессии ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogTail {
    path: Option<String>,
    dir: String,
    server_log: String,
    size: u64,
    text: String,
}

/// `GET /api/claude/sessions/:id/log?tail=<байт>` — хвост журнала сессии.
async fn session_log(State(desk): State<AppState>, Path(id): Path<String>, Query(q): Query<std::collections::HashMap<String, String>>) -> ApiResult {
    let dir = sessions_log_dir(&desk.paths.data_dir);
    let tail = q.get("tail").and_then(|t| t.parse::<u64>().ok()).unwrap_or(TAIL_DEFAULT).clamp(1024, TAIL_MAX);
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let server_log = crate::daylog::DayLog::new(crate::daylog::logs_dir(&desk.paths.data_dir)).path_for(&day);
    let path = desk_claude::session_log::find(&dir, &id);
    let (text, size) = match &path {
        Some(p) => (
            desk_claude::session_log::tail(p, tail).map_err(|e| ApiError::new(500, format!("Журнал не прочитать: {e}")))?,
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        ),
        None => (String::new(), 0),
    };
    Ok(Json(LogTail {
        path: path.map(|p| p.display().to_string()),
        dir: dir.display().to_string(),
        server_log: server_log.display().to_string(),
        size,
        text,
    })
    .into_response())
}

/// `POST /api/claude/sessions/:id/log/open` — открыть папку журналов в файловом менеджере.
async fn session_log_open(State(desk): State<AppState>, Extension(remote): Extension<Remote>, Path(_id): Path<String>) -> ApiResult {
    local_only(&remote)?;
    let dir = sessions_log_dir(&desk.paths.data_dir);
    let _ = std::fs::create_dir_all(&dir);
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    // Из AppImage в окружении его библиотеки (LD_LIBRARY_PATH, /tmp/.mount_*): с ними xdg-open,
    // Dolphin и kde-open падают молча. Запускаем с чистым окружением, как сборку обновления.
    let env = crate::update::build_env(std::env::vars(), None, &dirs::home_dir().unwrap_or_default());
    desk_claude::command::std_command(opener)
        .arg(&dir)
        .env_clear()
        .envs(env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| ApiError::new(500, format!("Не открыть {} ({opener}): {e}", dir.display())))?;
    Ok(Json(json!({ "ok": true, "dir": dir })).into_response())
}

// ---------- очередь и повтор ----------

async fn queue_remove(State(desk): State<AppState>, Path((id, item)): Path<(String, String)>) -> ApiResult {
    desk.claude().queue_remove(&id, &item).await?;
    Ok(Json(json!({ "ok": true })).into_response())
}

async fn queue_send(State(desk): State<AppState>, Path((id, item)): Path<(String, String)>) -> ApiResult {
    desk.claude().queue_send_now(&id, &item).await?;
    Ok(Json(json!({ "ok": true })).into_response())
}

#[derive(Deserialize, Default)]
struct RetryBody {
    #[serde(default)]
    model: Option<String>,
}

/// `POST /api/claude/sessions/:id/retry {model}` — прервать, сменить модель, повторить неотвеченное.
async fn retry(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let body: RetryBody = if body.is_empty() { RetryBody::default() } else { serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))? };
    let model = body.model.filter(|m| !m.trim().is_empty());
    tracing::info!("сессия {id}: сменить модель на {model:?} и повторить");
    let sent = desk.claude().retry_with_model(&id, model).await?;
    desk.failover.forget(&id);
    Ok(Json(json!({ "ok": true, "sent": sent })).into_response())
}

// ---------- ошибки CLIProxy ----------

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Upstream {
    /// Управляющий API ответил.
    pub ok: bool,
    pub error: Option<String>,
    /// С какого момента смотрели (unix, секунды).
    pub since: i64,
    /// Файлы `error-*.log` CLIProxy (ошибки запросов) за это время, свежие первыми.
    pub error_logs: Vec<ErrorLog>,
    /// Строки журнала CLIProxy с ошибками и предупреждениями (если он пишет журнал в файл).
    pub lines: Vec<String>,
    /// Что включить в CLIProxy, чтобы журналов было больше.
    pub hint: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct ErrorLog {
    pub name: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub modified: i64,
    #[serde(default, skip_deserializing)]
    pub excerpt: String,
}

/// Строка журнала CLIProxy, похожая на ошибку запроса.
pub fn interesting_line(line: &str) -> bool {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"(?i)\b(error|warn(ing)?|fail(ed)?|timeout|timed out|refused|unavailable|quota|status[=: ]+[45]\d\d|\b[45]\d\d\b)").unwrap()
    });
    RE.is_match(line)
}

/// Выдержка из файла ошибки: первая строка и хвост (ответ провайдера — в конце).
pub fn excerpt(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.to_string();
    }
    let first = text.lines().next().unwrap_or("");
    let mut cut = text.len() - max / 2;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    let head = desk_claude::session_log::clip(first, max / 2);
    format!("{head}\n…\n{}", &text[cut..])
}

/// `GET /api/claude/sessions/:id/upstream` — ошибки CLIProxy с начала текущего хода.
async fn upstream(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let since = desk
        .claude()
        .session(&id)
        .and_then(|s| s.turn)
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t.started_at).ok())
        .map(|t| t.timestamp() - 5)
        .unwrap_or_else(|| chrono::Utc::now().timestamp() - 15 * 60);
    Ok(Json(fetch_upstream(&desk, since).await).into_response())
}

pub async fn fetch_upstream(desk: &crate::desk::Desk, since: i64) -> Upstream {
    let mut out = Upstream { since, ..Default::default() };
    let Some(key) = management_key(&*desk.env) else {
        out.error = Some("Нет CLIPROXY_MANAGEMENT_KEY в ~/.cli-proxy-api/keys.env: ошибки CLIProxy не посмотреть".into());
        return out;
    };
    let target = match cliproxy_target(&*desk.env) {
        Ok(t) => t,
        Err(e) => {
            out.error = Some(format!("{e:#}"));
            return out;
        }
    };
    let get = |path: String| desk.http.get(format!("{}{path}", target.base_url)).bearer_auth(&key).timeout(Duration::from_secs(5)).send();
    #[derive(Deserialize)]
    struct Files {
        #[serde(default)]
        files: Vec<ErrorLog>,
    }
    match get("/v0/management/request-error-logs".into()).await {
        Ok(res) if res.status().is_success() => {
            out.ok = true;
            let files = res.json::<Files>().await.map(|f| f.files).unwrap_or_default();
            for mut f in files.into_iter().filter(|f| f.modified >= since).take(3) {
                if let Ok(r) = get(format!("/v0/management/request-error-logs/{}", crate::util::encode_uri_component(&f.name))).await {
                    f.excerpt = excerpt(&r.text().await.unwrap_or_default(), 3000);
                }
                out.error_logs.push(f);
            }
        }
        Ok(res) => out.error = Some(format!("CLIProxy: request-error-logs ответил {}", res.status().as_u16())),
        Err(e) => out.error = Some(format!("CLIProxy не отвечает: {e}")),
    }
    #[derive(Deserialize)]
    struct Lines {
        #[serde(default)]
        lines: Vec<String>,
    }
    match get(format!("/v0/management/logs?after={since}&limit=500")).await {
        Ok(res) if res.status().is_success() => {
            out.ok = true;
            let lines = res.json::<Lines>().await.map(|l| l.lines).unwrap_or_default();
            let picked: Vec<String> = lines.into_iter().filter(|l| interesting_line(l)).collect();
            out.lines = picked[picked.len().saturating_sub(40)..].to_vec();
        }
        Ok(_) => {
            out.hint = Some(
                "CLIProxy не пишет журнал в файл. В его config.yaml: observability.logs.logging-to-file: true (и request-log: true — полные запросы), затем перезапуск".into(),
            )
        }
        Err(_) => {}
    }
    if out.ok {
        tracing::debug!("CLIProxy: ошибок запросов {}, строк журнала {}", out.error_logs.len(), out.lines.len());
    }
    out
}

// ---------- локальный файл и буфер обмена ----------

/// Пути из `text/uri-list`, `x-special/gnome-copied-files`, `application/x-kde-cutselection`
/// или текста: `file://` (с `%XX`), `file://localhost/…`, абсолютные пути. Комментарии и
/// «copy»/«cut» пропускаются.
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line == "copy" || line == "cut" {
            continue;
        }
        let path = if let Some(rest) = line.strip_prefix("file://") {
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            if !rest.starts_with('/') {
                continue;
            }
            match percent_decode(rest) {
                Some(p) => p,
                None => continue,
            }
        } else if line.starts_with('/') {
            line.to_string()
        } else {
            continue;
        };
        out.push(PathBuf::from(path));
    }
    out
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Serialize, Debug, PartialEq)]
pub struct LocalFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub data: String,
}

/// Читает обычный файл по абсолютному пути (не больше [`MAX_LOCAL_FILE`]).
pub fn read_local_file(path: &FsPath) -> Result<LocalFile, String> {
    if !path.is_absolute() {
        return Err(format!("Нужен абсолютный путь: {}", path.display()));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("Нет файла {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Это не файл: {}", path.display()));
    }
    if meta.len() > MAX_LOCAL_FILE {
        return Err(crate::uploads::too_big(&path.display().to_string()));
    }
    let buf = std::fs::read(path).map_err(|e| format!("Не прочитать {}: {e}", path.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let mime = mime_guess::from_path(path).first().map(|m| m.essence_str().to_string()).unwrap_or_else(|| "application/octet-stream".into());
    Ok(LocalFile { name, mime, size: buf.len() as u64, data: base64::engine::general_purpose::STANDARD.encode(&buf) })
}

#[derive(Deserialize)]
struct LocalFileBody {
    path: String,
}

/// `POST /api/local-file {path}` — файл с этого компьютера (путь или `file://`) для вложения.
async fn local_file(Extension(remote): Extension<Remote>, body: Bytes) -> ApiResult {
    local_only(&remote)?;
    let body: LocalFileBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let path = parse_uri_list(&body.path).into_iter().next().ok_or_else(|| ApiError::new(400, format!("Не путь к файлу: {}", body.path)))?;
    let file = tokio::task::spawn_blocking(move || read_local_file(&path)).await.map_err(|e| ApiError::new(500, e.to_string()))?;
    match file {
        Ok(f) => Ok(Json(f).into_response()),
        Err(e) => {
            tracing::warn!("вставка файла: {e}");
            Err(ApiError::new(400, e))
        }
    }
}

/// Что брать из буфера обмена по списку его типов: картинку, список файлов или ничего.
#[derive(Debug, PartialEq, Eq)]
pub enum ClipChoice {
    Image(String),
    Files(String),
    Text,
    Nothing,
}

pub fn pick_clipboard(types: &[String]) -> ClipChoice {
    let has = |t: &str| types.iter().any(|x| x.trim() == t);
    // Dolphin кладёт text/uri-list (и application/x-kde-cutselection при вырезании), Nautilus — gnome-copied-files.
    for t in ["x-special/gnome-copied-files", "text/uri-list"] {
        if has(t) {
            return ClipChoice::Files(t.into());
        }
    }
    for t in ["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp"] {
        if has(t) {
            return ClipChoice::Image(t.into());
        }
    }
    if types.iter().any(|t| t.starts_with("image/")) {
        return ClipChoice::Image(types.iter().find(|t| t.starts_with("image/")).unwrap().clone());
    }
    if has("text/plain") || has("UTF8_STRING") || has("text/plain;charset=utf-8") {
        return ClipChoice::Text;
    }
    ClipChoice::Nothing
}

/// Ошибка запуска программы буфера: нет программы (`NotFound`, на любом языке системы) или другая.
#[derive(Debug, PartialEq, Eq)]
pub enum RunError {
    Missing,
    Failed(String),
}

async fn run(cmd: &str, args: &[&str]) -> Result<Vec<u8>, RunError> {
    let out = tokio::time::timeout(
        Duration::from_secs(4),
        desk_claude::command::tokio_command(cmd)
            .args(args)
            .env_clear()
            .envs(crate::update::build_env(std::env::vars(), None, &dirs::home_dir().unwrap_or_default()))
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| RunError::Failed(format!("{cmd}: нет ответа")))?
    .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { RunError::Missing } else { RunError::Failed(format!("{cmd}: {e}")) })?;
    if !out.status.success() {
        return Err(RunError::Failed(format!("{cmd}: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(out.stdout)
}

/// Чем читать буфер: `wl-paste` (Wayland) или `xclip` (X11 и XWayland).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipTool {
    WlPaste,
    Xclip,
}

/// Порядок попыток: под Wayland сначала `wl-paste`, потом `xclip` через XWayland (KDE: KWin
/// синхронизирует буферы) — без wl-clipboard вставка не должна молча ломаться; под X11 — `xclip`.
pub fn clip_tools(wayland: bool, x11: bool) -> Vec<ClipTool> {
    let mut v = Vec::new();
    if wayland {
        v.push(ClipTool::WlPaste);
    }
    if x11 || !wayland {
        v.push(ClipTool::Xclip);
    }
    v
}

async fn clip_read(tool: ClipTool, t: Option<&str>) -> Result<Vec<u8>, RunError> {
    match (tool, t) {
        (ClipTool::WlPaste, None) => run("wl-paste", &["--list-types"]).await,
        (ClipTool::WlPaste, Some(t)) => run("wl-paste", &["--no-newline", "--type", t]).await,
        (ClipTool::Xclip, None) => run("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"]).await,
        (ClipTool::Xclip, Some(t)) => run("xclip", &["-selection", "clipboard", "-t", t, "-o"]).await,
    }
}

/// Что сказать, если программы буфера нет.
fn missing_tool(tool: ClipTool) -> &'static str {
    match tool {
        ClipTool::WlPaste => "нет wl-paste (пакет wl-clipboard)",
        ClipTool::Xclip => "нет xclip (пакет xclip)",
    }
}

/// Последний вариант — внешние программы: Wayland — `wl-paste` (нет — `xclip` через XWayland),
/// X11 — `xclip`. Ошибки (`Err`) — по одной на программу.
async fn read_clipboard_tools() -> Result<Vec<LocalFile>, Vec<String>> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let mut errors = Vec::new();
    for tool in clip_tools(wayland, x11) {
        match clip_read(tool, None).await {
            Ok(types) => {
                let types: Vec<String> = String::from_utf8_lossy(&types).lines().map(str::to_string).collect();
                match read_clipboard_with(tool, &types).await {
                    // Пусто у одного (XWayland ещё не получил буфер) — пробуем следующий.
                    Ok(files) if files.is_empty() => continue,
                    Ok(files) => return Ok(files),
                    Err(e) => errors.push(e),
                }
            }
            Err(RunError::Missing) => errors.push(missing_tool(tool).into()),
            Err(RunError::Failed(e)) => errors.push(e),
        }
    }
    if errors.is_empty() {
        return Ok(vec![]);
    }
    Err(errors)
}

/// Буфер обмена: сначала родное чтение окна S.L.V.S. (`arboard`, без внешних программ), если
/// сервер работает внутри него; затем `wl-paste`/`xclip`. Ошибка — только если не вышло ничем.
async fn read_clipboard() -> Result<ClipboardContent, String> {
    let mut reasons = Vec::new();
    if let Some(native) = clipboard::native_reader() {
        match tokio::task::spawn_blocking(native).await.map_err(|e| e.to_string()).and_then(|r| r) {
            Ok(content) => return Ok(content),
            Err(e) => {
                tracing::warn!("буфер обмена (встроенное чтение): {e}");
                reasons.push(e);
            }
        }
    }
    match read_clipboard_tools().await {
        Ok(files) => Ok(ClipboardContent { files, text: None }),
        Err(errors) => {
            reasons.extend(errors);
            Err(clipboard::unavailable_message(&reasons))
        }
    }
}

async fn read_clipboard_with(tool: ClipTool, types: &[String]) -> Result<Vec<LocalFile>, String> {
    let read = |t: String| async move {
        clip_read(tool, Some(&t)).await.map_err(|e| match e {
            RunError::Missing => missing_tool(tool).to_string(),
            RunError::Failed(m) => m,
        })
    };
    match pick_clipboard(types) {
        ClipChoice::Image(t) => {
            let buf = read(t.clone()).await?;
            if buf.len() as u64 > MAX_LOCAL_FILE {
                return Err(clipboard_too_big());
            }
            let ext = t.rsplit('/').next().unwrap_or("png");
            Ok(vec![LocalFile {
                name: format!("буфер-{}.{ext}", chrono::Local::now().format("%H%M%S")),
                mime: t,
                size: buf.len() as u64,
                data: base64::engine::general_purpose::STANDARD.encode(&buf),
            }])
        }
        ClipChoice::Files(t) => {
            let text = String::from_utf8_lossy(&read(t.clone()).await?).into_owned();
            let paths = parse_uri_list(&text);
            // Список без файлов (ссылки http) — может, рядом есть картинка.
            if paths.is_empty() {
                let rest: Vec<String> = types.iter().filter(|x| x.trim() != t).cloned().collect();
                return Box::pin(read_clipboard_with(tool, &rest)).await;
            }
            clipboard::files_from(paths)
        }
        ClipChoice::Text => {
            // Скопированный путь к файлу — тоже файл.
            let text = String::from_utf8_lossy(&clip_read(tool, Some("text/plain")).await.unwrap_or_default()).into_owned();
            let paths = parse_uri_list(&text);
            if paths.is_empty() {
                return Ok(vec![]);
            }
            clipboard::files_from(paths)
        }
        ClipChoice::Nothing => Ok(vec![]),
    }
}

/// `POST /api/local-clipboard` — файлы и картинка из системного буфера (когда WebKit их не отдал).
async fn local_clipboard(Extension(remote): Extension<Remote>) -> ApiResult {
    local_only(&remote)?;
    match read_clipboard().await {
        Ok(content) => Ok(Json(content).into_response()),
        Err(e) => {
            tracing::warn!("буфер обмена: {e}");
            Err(ApiError::new(500, e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists() {
        let gnome = "copy\nfile:///home/u/%D0%A1%D0%BA%D1%80%D0%B8%D0%BD%201.png\nfile:///tmp/a%20b.txt";
        assert_eq!(parse_uri_list(gnome), vec![PathBuf::from("/home/u/Скрин 1.png"), PathBuf::from("/tmp/a b.txt")]);
        let uri = "# comment\r\nfile://localhost/etc/hosts\r\nhttps://example.com/x.png\r\n";
        assert_eq!(parse_uri_list(uri), vec![PathBuf::from("/etc/hosts")]);
        assert_eq!(parse_uri_list("/home/u/shot.png\nrelative/x"), vec![PathBuf::from("/home/u/shot.png")]);
        assert!(parse_uri_list("file://host/x").is_empty());
        assert!(parse_uri_list("file:///bad%zz").is_empty());
        assert_eq!(parse_uri_list("file:///x%"), vec![PathBuf::from("/x%")]);
    }

    #[test]
    fn clipboard_tools_fall_back_to_xwayland() {
        assert_eq!(clip_tools(true, true), vec![ClipTool::WlPaste, ClipTool::Xclip]);
        assert_eq!(clip_tools(true, false), vec![ClipTool::WlPaste]);
        assert_eq!(clip_tools(false, true), vec![ClipTool::Xclip]);
        assert_eq!(clip_tools(false, false), vec![ClipTool::Xclip]);
    }

    #[test]
    fn local_file_rules() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("s.png");
        std::fs::write(&png, b"\x89PNG").unwrap();
        let f = read_local_file(&png).unwrap();
        assert_eq!((f.name.as_str(), f.mime.as_str(), f.size), ("s.png", "image/png", 4));
        assert!(read_local_file(FsPath::new("rel.png")).unwrap_err().contains("абсолютный"));
        assert!(read_local_file(dir.path()).unwrap_err().contains("не файл"));
        assert!(read_local_file(&dir.path().join("nope")).is_err());
        let big = dir.path().join("big.bin");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_LOCAL_FILE + 1).unwrap();
        assert!(read_local_file(&big).unwrap_err().contains("Файл больше 50 МБ: "));
        // Ровно предел — ещё читается.
        std::fs::File::create(&big).unwrap().set_len(MAX_LOCAL_FILE).unwrap();
        assert_eq!(read_local_file(&big).unwrap().size, MAX_LOCAL_FILE);
    }

    #[test]
    fn clipboard_choice() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_clipboard(&t(&["text/plain", "image/png"])), ClipChoice::Image("image/png".into()));
        assert_eq!(pick_clipboard(&t(&["text/uri-list", "x-special/gnome-copied-files", "application/x-kde-cutselection"])), ClipChoice::Files("x-special/gnome-copied-files".into()));
        assert_eq!(pick_clipboard(&t(&["text/uri-list", "text/plain"])), ClipChoice::Files("text/uri-list".into()));
        assert_eq!(pick_clipboard(&t(&["image/x-qt-image"])), ClipChoice::Image("image/x-qt-image".into()));
        assert_eq!(pick_clipboard(&t(&["UTF8_STRING"])), ClipChoice::Text);
        assert_eq!(pick_clipboard(&t(&["TARGETS"])), ClipChoice::Nothing);
    }

    #[test]
    fn upstream_helpers() {
        assert!(interesting_line("time=… level=error msg=\"upstream 502\""));
        assert!(interesting_line("[cursor] request failed: status=429"));
        assert!(!interesting_line("[gin] 200 | GET /v1/models"));
        let long = format!("POST /v1/messages\n{}\nresponse: 502 Bad Gateway", "x".repeat(5000));
        let e = excerpt(&long, 300);
        assert!(e.starts_with("POST /v1/messages") && e.ends_with("502 Bad Gateway") && e.len() < 400);
    }

    // ---------- маршруты целиком: большая картинка, локальный файл, журнал ----------

    use crate::claude_api::*;
    use async_trait::async_trait;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    struct Capture {
        state: SessionState,
        sent: Mutex<Vec<OutgoingMessage>>,
    }

    #[async_trait]
    impl ClaudeBackend for Capture {
        async fn create_session(&self, _r: CreateSession) -> ClaudeResult<SessionState> {
            Err(ClaudeError::NotImplemented)
        }
        fn session(&self, id: &str) -> Option<SessionState> {
            (id == self.state.id).then(|| self.state.clone())
        }
        fn subscribe(&self, _id: &str) -> ClaudeResult<SessionEvents> {
            Err(ClaudeError::SessionNotFound)
        }
        async fn send(&self, _id: &str, m: OutgoingMessage) -> ClaudeResult<()> {
            self.sent.lock().unwrap().push(m);
            Ok(())
        }
        async fn answer(&self, _id: &str, _r: &str, _a: PermissionAnswer) -> ClaudeResult<()> {
            Ok(())
        }
        async fn interrupt(&self, _id: &str) -> ClaudeResult<()> {
            Ok(())
        }
        async fn set_mode(&self, _id: &str, _m: PermissionMode) -> ClaudeResult<()> {
            Ok(())
        }
        async fn close_session(&self, _id: &str) {}
        async fn close_all(&self) {}
        fn active_sessions(&self, _p: Option<&str>, _t: TaskFilter<'_>) -> Vec<SessionState> {
            vec![self.state.clone()]
        }
        async fn load_history(&self, _s: &str, _c: &str) -> ClaudeResult<Vec<ChatItem>> {
            Ok(vec![])
        }
        fn stored_sessions(&self, _p: &str, _t: Option<&str>) -> Vec<StoredSession> {
            vec![]
        }
        fn find_stored_session(&self, _s: &str) -> Option<StoredSession> {
            None
        }
        fn stored_session_count(&self, _p: &str, _t: &str) -> usize {
            0
        }
    }

    fn state() -> SessionState {
        serde_json::from_value(json!({
            "id": "s1", "sdkSessionId": null, "projectId": "mega", "taskKey": null, "coordinator": false, "title": "t",
            "status": "running", "permissionMode": null, "model": "cursor/gemini-4-pro", "cwd": "/w", "costUsd": 0.0,
            "createdAt": "t", "mcp": [], "error": null
        }))
        .unwrap()
    }

    struct Panel {
        base: String,
        backend: Arc<Capture>,
        data: PathBuf,
        _tmp: tempfile::TempDir,
    }

    async fn panel(remote: bool) -> Panel {
        let tmp = tempfile::tempdir().unwrap();
        let mut env = crate::config::tests::fake_env(tmp.path());
        env.vars.insert("CLIPROXY_KEYS".into(), tmp.path().join("none.env").to_string_lossy().into_owned());
        let config = json!({"projects": [{"id": "mega", "name": "Gearsmiths"}]});
        let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
        let data = tmp.path().join("data");
        let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: data.clone(), web_dist: tmp.path().join("dist") };
        let desk = crate::desk::Desk::new(paths, cfg, Arc::new(env));
        let backend = Arc::new(Capture { state: state(), sent: Mutex::default() });
        desk.set_claude(backend.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = crate::app::router(desk.clone()).layer(axum::Extension(Remote(remote)));
        tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
        Panel { base: format!("http://{addr}"), backend, data, _tmp: tmp }
    }

    /// Несжимаемые байты PNG нужного размера (скриншот 3–7 МБ).
    fn noise_png(bytes: usize) -> String {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut x: u32 = 1;
        while v.len() < bytes {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            v.push(x as u8);
        }
        base64::engine::general_purpose::STANDARD.encode(v)
    }

    #[tokio::test]
    async fn big_screenshots_go_through_send_route() {
        let p = panel(false).await;
        let http = reqwest::Client::new();
        // 3,6 МБ (≈4,8 МБ base64 — больше прежних 2 МБ axum по умолчанию) и 6 МБ.
        let body = json!({ "text": "смотри", "attachments": [
            { "name": "shot.png", "mime": "image/png", "data": noise_png(3_600_000), "note": "уменьшена с 7,4 до 3,4 МБ" },
            { "name": "huge.png", "mime": "image/png", "data": noise_png(6_000_000) }
        ]});
        let res = http.post(format!("{}/api/claude/sessions/s1/message", p.base)).json(&body).send().await.unwrap();
        assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
        let sent = p.backend.sent.lock().unwrap().pop().expect("сообщение дошло до бэкенда");
        assert_eq!(sent.images.len(), 1, "картинка до 5 МБ — блоком");
        assert_eq!(sent.images[0].data.len(), noise_png(3_600_000).len());
        assert_eq!(sent.attachments.len(), 2);
        assert_eq!(sent.attachments[0].note.as_deref(), Some("уменьшена с 7,4 до 3,4 МБ"));
        assert!(sent.attachments[1].note.as_deref().unwrap().contains("модель прочитает файл сама"), "{:?}", sent.attachments[1]);
        assert_eq!(sent.prompt.matches("[Вложение:").count(), 2);
        let saved: Vec<_> = std::fs::read_dir(p.data.join("uploads").join("mega")).unwrap().flatten().collect();
        assert_eq!(saved.len(), 2);

        // 55 МБ проходит предел тела и отклоняется понятным текстом, а не пустой ошибкой.
        let big = "A".repeat((55 * 1024 * 1024usize).div_ceil(3) * 4);
        let body = format!(r#"{{"text":"x","attachments":[{{"name":"big.bin","mime":"application/octet-stream","data":"{big}"}}]}}"#);
        let post = |url: String, body: Vec<u8>| http.post(url).header("content-type", "application/json").body(body).send();
        let res = post(format!("{}/api/claude/sessions/s1/message", p.base), body.into_bytes()).await.unwrap();
        assert_eq!(res.status(), 400);
        assert!(res.text().await.unwrap().contains("Файл больше 50 МБ: big.bin"));
        // Тело больше `MAX_BODY` (~101 МБ, а не 10 × 50 МБ) сервер не принимает.
        let res = post(format!("{}/api/claude/uploads/mega", p.base), vec![b' '; crate::uploads::MAX_BODY + 1]).await.unwrap();
        assert_eq!(res.status(), 413);
    }

    #[tokio::test]
    async fn local_routes_only_on_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Скрин 1.png");
        std::fs::write(&file, b"\x89PNGdata").unwrap();
        let uri = format!("file://{}", file.display().to_string().replace(' ', "%20"));
        let http = reqwest::Client::new();

        let local = panel(false).await;
        let res = http.post(format!("{}/api/local-file", local.base)).json(&json!({ "path": uri })).send().await.unwrap();
        assert_eq!(res.status(), 200);
        let v: serde_json::Value = res.json().await.unwrap();
        assert_eq!((v["name"].as_str(), v["mime"].as_str(), v["size"].as_u64()), (Some("Скрин 1.png"), Some("image/png"), Some(8)));
        let res = http.post(format!("{}/api/local-file", local.base)).json(&json!({ "path": dir.path() })).send().await.unwrap();
        assert_eq!(res.status(), 400);
        let res = http.post(format!("{}/api/local-file", local.base)).json(&json!({ "path": "relative.png" })).send().await.unwrap();
        assert_eq!(res.status(), 400);

        let phone = panel(true).await;
        for path in ["/api/local-file", "/api/local-clipboard", "/api/claude/sessions/s1/log/open"] {
            let res = http.post(format!("{}{path}", phone.base)).json(&json!({ "path": uri })).send().await.unwrap();
            assert_eq!(res.status(), 403, "{path} с телефона");
        }
    }

    #[tokio::test]
    async fn session_log_route_reads_tail() {
        let p = panel(false).await;
        let log = desk_claude::session_log::SessionLog::open(&sessions_log_dir(&p.data), "s1");
        log.write("spawn", "claude --model cursor/gemini-4-pro");
        log.write("retry", "повтор 3/10: server_error");
        drop(log);
        let v: serde_json::Value = reqwest::get(format!("{}/api/claude/sessions/s1/log?tail=4096", p.base)).await.unwrap().json().await.unwrap();
        assert!(v["text"].as_str().unwrap().contains("повтор 3/10"), "{v}");
        assert!(v["path"].as_str().unwrap().ends_with("-s1.log"));
        let v: serde_json::Value = reqwest::get(format!("{}/api/claude/sessions/nope/log", p.base)).await.unwrap().json().await.unwrap();
        assert_eq!(v["path"], serde_json::Value::Null);
        // Без ключа управления CLIProxy — понятная ошибка, а не 500.
        let v: serde_json::Value = reqwest::get(format!("{}/api/claude/sessions/s1/upstream", p.base)).await.unwrap().json().await.unwrap();
        assert!(v["error"].as_str().unwrap().contains("CLIPROXY_MANAGEMENT_KEY"), "{v}");
    }
}
