//! Удаление старых чатов: запись в `DATA_DIR/sessions.json`, журналы сессии и (по желанию) транскрипт
//! Claude Code `~/.claude/projects/<папка>/<id>.jsonl` с соседями (`<id>/` субагентов, `tasks/<id>`,
//! `todos/<id>-*.json`, `file-history/<id>`, `session-env/<id>`).
//!
//! * `GET /api/claude/sessions/stored?project=` — все сохранённые чаты проекта: заголовок, даты,
//!   ходы, размер транскрипта, открыт ли, нельзя ли удалить (куратор, задача доски в работе).
//! * `DELETE /api/claude/sessions/stored/:sdkId?files=1` — удалить один чат; открытый сначала закрывается.
//! * `POST /api/claude/sessions/stored/cleanup {project?, olderThanDays?, emptyOnly?, ids?, files?}` —
//!   пачкой; без `ids` открытые чаты пропускаются. «Пустой» — нет сообщений владельца или меньше 2 ходов.
//! * `POST /api/claude/sessions/stored/undo {token}` — вернуть удалённое.
//!
//! Запись из sessions.json убирается сразу, а файлы (журналы, транскрипт) удаляются через
//! [`UNDO_WINDOW`]: до этого «Отменить» возвращает записи и ничего не теряется. Если за окно чат
//! снова продолжили, его файлы не трогаются.
//!
//! Телефон (удалённый вход) удаляет записи, но не транскрипт (`files=1` — 403): файл разговора нужен
//! `claude --resume` в терминале, и стирать его разрешено только с этого компьютера.
//! Вложения не удаляются: они общие на проект (`uploads/<проект>/`), не на чат; учёт моделей тоже остаётся.

use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::{ApiError, AppState};
use crate::claude_api::{StoredSession, TaskFilter};
use crate::Desk;

type ApiResult = Result<Response, ApiError>;

/// Сколько держать удалённое для «Отменить», прежде чем стирать файлы.
pub const UNDO_WINDOW: Duration = Duration::from_secs(10);

/// Ходы транскрипта: сообщения владельца и сколько из них получили ответ.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptStats {
    pub user_messages: usize,
    pub turns: usize,
}

impl TranscriptStats {
    /// «Пустой» чат: владелец ничего не писал или меньше двух ходов.
    pub fn empty(&self) -> bool {
        self.user_messages == 0 || self.turns < 2
    }
}

struct Pending {
    entries: Vec<Value>,
    ids: Vec<String>,
    files: bool,
}

/// Удалённое, ждущее конца окна отмены, и кэш разбора транскриптов.
pub struct Chats {
    claude_dir: Mutex<PathBuf>,
    window: Mutex<Duration>,
    pending: Mutex<HashMap<String, Pending>>,
    stats: Mutex<HashMap<PathBuf, (SystemTime, u64, TranscriptStats)>>,
}

impl Default for Chats {
    fn default() -> Self {
        Self::new(desk_claude::history::claude_config_dir())
    }
}

impl Chats {
    pub fn new(claude_dir: PathBuf) -> Self {
        Self {
            claude_dir: Mutex::new(claude_dir),
            window: Mutex::new(UNDO_WINDOW),
            pending: Mutex::new(HashMap::new()),
            stats: Mutex::new(HashMap::new()),
        }
    }

    pub fn claude_dir(&self) -> PathBuf {
        self.claude_dir.lock().unwrap().clone()
    }

    /// Тесты: своя папка `~/.claude` и короткое окно отмены.
    pub fn configure(&self, claude_dir: PathBuf, window: Duration) {
        *self.claude_dir.lock().unwrap() = claude_dir;
        *self.window.lock().unwrap() = window;
    }

    pub fn window(&self) -> Duration {
        *self.window.lock().unwrap()
    }

    /// Разбор транскрипта с кэшем по (mtime, размер).
    fn stats_of(&self, path: &FsPath) -> TranscriptStats {
        let Ok(meta) = std::fs::metadata(path) else { return TranscriptStats::default() };
        let key = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
        if let Some((m, l, s)) = self.stats.lock().unwrap().get(path) {
            if (*m, *l) == key {
                return *s;
            }
        }
        let s = std::fs::read_to_string(path).map(|t| transcript_stats(&t)).unwrap_or_default();
        self.stats.lock().unwrap().insert(path.to_path_buf(), (key.0, key.1, s));
        s
    }
}

/// Текст сообщения владельца (не результат инструмента, не служебная вставка CLI).
fn user_prompt(entry: &Value) -> bool {
    if ["isMeta", "isSidechain", "isCompactSummary"].iter().any(|k| entry[*k].as_bool() == Some(true)) {
        return false;
    }
    let content = &entry["message"]["content"];
    let real = |t: &str| {
        let t = t.trim_start();
        !t.is_empty() && !t.starts_with("<local-command") && !t.starts_with("<command-") && !t.starts_with("Caveat:")
    };
    match content {
        Value::String(t) => real(t),
        Value::Array(blocks) => blocks.iter().any(|b| b["type"] == "text" && b["text"].as_str().is_some_and(real)),
        _ => false,
    }
}

/// Сообщения владельца и ходы (сообщение, на которое пришёл ответ) в тексте транскрипта.
pub fn transcript_stats(text: &str) -> TranscriptStats {
    let mut s = TranscriptStats::default();
    let mut waiting = false;
    for line in text.lines() {
        // Дешёвый отсев: разбираем только строки, где вообще есть такие типы.
        let user = line.contains("\"user\"");
        let assistant = line.contains("\"assistant\"");
        if !user && !assistant {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("user") if user_prompt(&v) => {
                s.user_messages += 1;
                waiting = true;
            }
            Some("assistant") if waiting && v["isSidechain"].as_bool() != Some(true) => {
                s.turns += 1;
                waiting = false;
            }
            _ => {}
        }
    }
    s
}

fn is_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok()
}

/// Файлы Claude Code этого разговора, которые есть на диске: транскрипт(ы) и соседи.
pub fn transcript_files(claude_dir: &FsPath, id: &str) -> Vec<PathBuf> {
    if !is_uuid(id) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(projects) = std::fs::read_dir(claude_dir.join("projects")) {
        for p in projects.flatten() {
            let dir = p.path();
            out.push(dir.join(format!("{id}.jsonl")));
            out.push(dir.join(id));
        }
    }
    for sub in ["tasks", "file-history", "session-env"] {
        out.push(claude_dir.join(sub).join(id));
    }
    if let Ok(todos) = std::fs::read_dir(claude_dir.join("todos")) {
        for t in todos.flatten() {
            if t.file_name().to_string_lossy().starts_with(id) {
                out.push(t.path());
            }
        }
    }
    out.retain(|p| p.exists());
    out
}

fn size_of(path: &FsPath) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).map(|it| it.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
}

fn remove_path(path: &FsPath) {
    let r = if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    match r {
        Ok(()) => tracing::info!("чаты: удалён {}", path.display()),
        Err(e) => tracing::warn!("чаты: не удалить {}: {e}", path.display()),
    }
}

/// Журналы сессий, которые принадлежат только удаляемым разговорам: строка `сессия CLI <id>`
/// (или `продолжение Some("<id>")` у продолжения) — и ни одного разговора, который остаётся.
pub fn session_logs_of(dir: &FsPath, ids: &HashSet<String>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".log") || name.ends_with(".log.1")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let mut owners: HashSet<String> = HashSet::new();
        for line in text.lines() {
            if let Some(rest) = line.split("сессия CLI ").nth(1) {
                owners.insert(rest.split_whitespace().next().unwrap_or("").to_string());
            }
            if let Some(rest) = line.split("продолжение Some(\"").nth(1) {
                owners.insert(rest.split('"').next().unwrap_or("").to_string());
            }
        }
        owners.remove("");
        if !owners.is_empty() && owners.iter().all(|o| ids.contains(o)) {
            out.push(e.path());
        }
    }
    out
}

/// Почему чат нельзя удалить: куратор проекта или задача доски, которая ещё не закрыта.
pub fn protection(desk: &Desk, s: &StoredSession) -> Option<String> {
    let board = desk.board.get(&s.project_id);
    let backend = desk.claude();
    let live_sdk = |sid: Option<&str>| sid.and_then(|id| backend.session(id)).and_then(|st| st.sdk_session_id);
    let id = s.sdk_session_id.as_str();
    if board.curator.sdk_session_id.as_deref() == Some(id) || live_sdk(board.curator.session_id.as_deref()).as_deref() == Some(id) {
        return Some("Это чат куратора проекта: его ведёт доска. Удалять его нельзя.".into());
    }
    let by_key = crate::board::session::task_of_key(s.task_key.as_deref());
    // По ключу задачи — только пока у задачи нет своего разговора или это он: после «Очистить
    // историю» прежний разговор задачи — обычный старый чат.
    let task = board.tasks.iter().find(|t| {
        let current = t.sdk_session_id.as_deref();
        (Some(t.id.as_str()) == by_key && current.is_none_or(|c| c == id)) || current == Some(id) || live_sdk(t.session_id.as_deref()).as_deref() == Some(id)
    })?;
    let cancelled = task.phase_status.as_deref() == Some("exited") && task.pending_phase.is_none() && task.blocked_reason.as_deref() == Some("остановлена");
    if task.status == "done" || cancelled {
        return None;
    }
    Some(format!("Чат привязан к задаче доски «{}», она ещё не закрыта: сначала завершите или остановите задачу.", task.title))
}

/// Чат для менеджера.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatInfo {
    #[serde(flatten)]
    pub session: StoredSession,
    pub user_messages: usize,
    pub turns: usize,
    pub empty: bool,
    /// Размер файлов Claude Code (транскрипт и соседи), байт.
    pub size: u64,
    pub transcript: bool,
    /// Открыт сейчас (процесс claude работает).
    pub live: bool,
    /// Почему нельзя удалить.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<String>,
    /// Старый чат проекта со своей доской: его можно «Сделать куратором».
    pub can_adopt: bool,
}

fn live_ids(desk: &Desk) -> HashMap<String, String> {
    desk.claude()
        .active_sessions(None, TaskFilter::Any)
        .into_iter()
        .filter_map(|s| s.sdk_session_id.map(|sdk| (sdk, s.id)))
        .collect()
}

/// Сохранённые чаты (проекта или все), свежие первыми.
pub fn list(desk: &Desk, project: Option<&str>) -> Vec<ChatInfo> {
    let live = live_ids(desk);
    let dir = desk.chats.claude_dir();
    desk.claude()
        .all_stored_sessions()
        .into_iter()
        .filter(|s| project.is_none_or(|p| s.project_id == p))
        .map(|s| {
            let transcript = desk_claude::history::find_transcript(&dir, &s.sdk_session_id, s.cwd.as_deref());
            let stats = transcript.as_deref().map(|p| desk.chats.stats_of(p)).unwrap_or_default();
            let size = transcript_files(&dir, &s.sdk_session_id).iter().map(|p| size_of(p)).sum();
            let locked = protection(desk, &s);
            ChatInfo {
                can_adopt: locked.is_none() && s.task_key.is_none() && crate::board::native(&desk.config(), &s.project_id),
                user_messages: stats.user_messages,
                turns: stats.turns,
                empty: stats.empty(),
                size,
                transcript: transcript.is_some(),
                live: live.contains_key(&s.sdk_session_id),
                locked,
                session: s,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub sdk_session_id: String,
    pub title: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    pub removed: Vec<StoredSession>,
    pub skipped: Vec<Skipped>,
    pub files: bool,
    /// Для `POST …/undo`; `None` — ничего не удалено.
    pub undo_token: Option<String>,
    pub undo_ms: u64,
}

/// Убрать записи (открытые сессии закрыть), а файлы — по истечении окна отмены.
pub async fn remove(desk: &Arc<Desk>, list: Vec<StoredSession>, files: bool, skipped: Vec<Skipped>) -> Removal {
    let backend = desk.claude();
    let live = live_ids(desk);
    for s in &list {
        if let Some(sid) = live.get(&s.sdk_session_id) {
            desk.claude_stop.touched(sid, Some(&s.sdk_session_id)).await;
            backend.close_session(sid).await;
        }
    }
    let ids: Vec<String> = list.iter().map(|s| s.sdk_session_id.clone()).collect();
    let entries = backend.take_stored_sessions(&ids);
    let window = desk.chats.window();
    let undo_token = (!ids.is_empty()).then(|| {
        let token = uuid::Uuid::new_v4().simple().to_string();
        desk.chats.pending.lock().unwrap().insert(token.clone(), Pending { entries, ids: ids.clone(), files });
        let (desk2, t2) = (desk.clone(), token.clone());
        tokio::spawn(async move {
            tokio::time::sleep(window).await;
            finalize(&desk2, &t2).await;
        });
        token
    });
    tracing::info!("чаты: убрано {} (файлы Claude Code: {files})", ids.len());
    Removal { removed: list, skipped, files, undo_token, undo_ms: window.as_millis() as u64 }
}

/// Окно отмены прошло: удалить журналы и (если просили) файлы Claude Code. Чаты, которые за это
/// время снова появились (продолжили), не трогаются.
pub async fn finalize(desk: &Arc<Desk>, token: &str) {
    let Some(p) = desk.chats.pending.lock().unwrap().remove(token) else { return };
    let backend = desk.claude();
    let live = live_ids(desk);
    let ids: HashSet<String> = p.ids.into_iter().filter(|id| backend.find_stored_session(id).is_none() && !live.contains_key(id)).collect();
    if ids.is_empty() {
        return;
    }
    let logs = crate::diag::sessions_log_dir(&desk.paths.data_dir);
    let claude_dir = desk.chats.claude_dir();
    let files = p.files;
    let _ = tokio::task::spawn_blocking(move || {
        for path in session_logs_of(&logs, &ids) {
            remove_path(&path);
        }
        if files {
            for id in &ids {
                for path in transcript_files(&claude_dir, id) {
                    remove_path(&path);
                }
            }
        }
    })
    .await;
}

/// «Отменить»: вернуть записи; файлы ещё не тронуты. `None` — окно уже закрылось.
pub fn undo(desk: &Desk, token: &str) -> Option<Vec<String>> {
    let p = desk.chats.pending.lock().unwrap().remove(token)?;
    desk.claude().restore_stored_sessions(p.entries);
    Some(p.ids)
}

// ---------- маршруты ----------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/claude/sessions/stored", get(list_route))
        .route("/api/claude/sessions/stored/cleanup", post(cleanup_route))
        .route("/api/claude/sessions/stored/undo", post(undo_route))
        .route("/api/claude/sessions/stored/{sdk}", delete(delete_route))
        .route("/api/claude/sessions/stored/{sdk}/items", get(read_route))
}

fn flag(v: Option<&String>) -> bool {
    v.is_some_and(|v| v == "1" || v == "true")
}

async fn list_route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let project = q.get("project").filter(|p| !p.is_empty()).cloned();
    let chats = tokio::task::spawn_blocking(move || list(&desk, project.as_deref())).await.map_err(anyhow::Error::from)?;
    Ok(Json(chats).into_response())
}

async fn delete_route(
    State(desk): State<AppState>,
    Path(sdk): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let files = flag(q.get("files"));
    let Some(s) = desk.claude().find_stored_session(&sdk) else {
        return Err(ApiError::new(404, "Такого чата нет в списке (уже удалён?)"));
    };
    if let Some(reason) = protection(&desk, &s) {
        return Err(ApiError::new(409, reason));
    }
    Ok(Json(remove(&desk, vec![s], files, vec![]).await).into_response())
}

/// `GET …/stored/:sdk/items?limit=` — прочитать старый чат без запуска процесса: хвост ленты из
/// транскрипта Claude Code (по умолчанию 200 элементов).
async fn read_route(State(desk): State<AppState>, Path(sdk): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let Some(s) = desk.claude().find_stored_session(&sdk) else {
        return Err(ApiError::new(404, "Такого чата нет в списке (уже удалён?)"));
    };
    let limit = q.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(200).clamp(1, 2000);
    let cwd = s.cwd.clone().unwrap_or_default();
    let items = desk.claude().load_history(&sdk, &cwd).await.map_err(|e| ApiError::new(500, format!("{e}")))?;
    let older = items.len().saturating_sub(limit);
    Ok(Json(serde_json::json!({ "session": s, "items": &items[older..], "older": older })).into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CleanupBody {
    project: Option<String>,
    older_than_days: Option<f64>,
    empty_only: bool,
    ids: Option<Vec<String>>,
    files: bool,
}

/// Что попадёт под пачку (без удаления): записи и пропущенные с причиной.
fn select(desk: &Desk, b: &CleanupBody) -> (Vec<StoredSession>, Vec<Skipped>) {
    let live = live_ids(desk);
    let cutoff = b.older_than_days.map(|d| chrono::Utc::now() - chrono::Duration::milliseconds((d * 86_400_000.0) as i64));
    let all = desk.claude().all_stored_sessions();
    let mut picked = Vec::new();
    let mut skipped = Vec::new();
    if let Some(ids) = &b.ids {
        for id in ids {
            if !all.iter().any(|s| &s.sdk_session_id == id) {
                skipped.push(Skipped { sdk_session_id: id.clone(), title: String::new(), reason: "нет в списке".into() });
            }
        }
    }
    let dir = desk.chats.claude_dir();
    for s in all {
        if b.project.as_deref().is_some_and(|p| p != s.project_id) {
            continue;
        }
        if b.ids.as_ref().is_some_and(|ids| !ids.contains(&s.sdk_session_id)) {
            continue;
        }
        if let Some(cut) = cutoff {
            let at = chrono::DateTime::parse_from_rfc3339(&s.last_active_at).map(|t| t.with_timezone(&chrono::Utc));
            if !at.is_ok_and(|t| t < cut) {
                continue;
            }
        }
        if b.empty_only {
            let stats = desk_claude::history::find_transcript(&dir, &s.sdk_session_id, s.cwd.as_deref())
                .map(|p| desk.chats.stats_of(&p))
                .unwrap_or_default();
            if !stats.empty() {
                continue;
            }
        }
        let skip = |reason: String| Skipped { sdk_session_id: s.sdk_session_id.clone(), title: s.title.clone(), reason };
        if let Some(reason) = protection(desk, &s) {
            skipped.push(skip(reason));
        } else if b.ids.is_none() && live.contains_key(&s.sdk_session_id) {
            skipped.push(skip("открыт сейчас".into()));
        } else {
            picked.push(s);
        }
    }
    (picked, skipped)
}

async fn cleanup_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let b: CleanupBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Неверное тело запроса: {e}")))?;
    if b.ids.is_none() && b.older_than_days.is_none() && !b.empty_only {
        return Err(ApiError::new(400, "Укажите, что удалять: ids, olderThanDays или emptyOnly"));
    }
    let files = b.files;
    let (picked, skipped) = {
        let desk = desk.clone();
        tokio::task::spawn_blocking(move || select(&desk, &b)).await.map_err(anyhow::Error::from)?
    };
    Ok(Json(remove(&desk, picked, files, skipped).await).into_response())
}

#[derive(Deserialize)]
struct UndoBody {
    token: String,
}

async fn undo_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let b: UndoBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Неверное тело запроса: {e}")))?;
    match undo(&desk, &b.token) {
        Some(ids) => Ok(Json(serde_json::json!({ "ok": true, "restored": ids })).into_response()),
        None => Err(ApiError::new(410, "Поздно: окно отмены закрылось, чаты уже удалены")),
    }
}

#[cfg(test)]
mod tests;
