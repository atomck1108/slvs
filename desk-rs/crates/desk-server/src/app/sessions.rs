//! Чаты Claude: сессии, сообщения, режим и модель, список моделей.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::claude_api::{
    ClaudeError, ClaudeLaunch, CreateSession, OutgoingMessage, PermissionAnswer, PermissionMode, SessionState, SessionsForContext,
    TaskFilter,
};
use crate::cliproxy::cliproxy_target;
use crate::desk::Desk;
use crate::projects::{claude_setup, require_work_project};
use crate::tasks::{get_task, task_context};
use crate::uploads::{attachment_lines, ensure_uploads_dir, save_attachments, IncomingAttachment};
use crate::work_tasks::{get_work_task, work_task_context};

use super::status::keep_alive;
use super::{body_json, is_fresh, ok_json, ok_true, parse_id, ApiError, ApiResult, AppState};

fn task_key_param(v: Option<&String>) -> Option<String> {
    v.filter(|s| !s.is_empty() && s.as_str() != "none").cloned()
}

async fn claude_sessions(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let project_id = q.get("project").cloned().unwrap_or_else(|| desk.config().default_project_id().into());
    // Старый фронт присылал taskId — это главный проект.
    let task_key = task_key_param(q.get("task").or(q.get("taskId")));
    // Задача своей доски (страница «Задачи» `agtx:<id>`, номер Redmine, `board:<id>`): у неё один
    // чат — сессия её агента; панель на странице задачи видит его, а не пустой «Чат задачи».
    let native = crate::board::native(&desk.config(), &project_id);
    if let Some(id) = task_key.as_deref().filter(|_| native).and_then(|k| crate::board::session::board_task_of_key(&desk, &project_id, Some(k))) {
        return ok_json(crate::board::session::task_chat_sessions(&desk, &project_id, &id));
    }
    let backend = desk.claude();
    let active = backend.active_sessions(Some(&project_id), TaskFilter::Is(task_key.as_deref()));
    let stored = backend
        .stored_sessions(&project_id, task_key.as_deref())
        .into_iter()
        .filter(|s| !active.iter().any(|a| a.sdk_session_id.as_deref() == Some(s.sdk_session_id.as_str())))
        .collect();
    let board = (task_key.is_none() && crate::board::native(&desk.config(), &project_id)).then(|| crate::board::session::chat_slots(&desk, &project_id));
    ok_json(SessionsForContext { active, stored, board })
}

async fn session_title(desk: &Desk, project_id: &str, task_key: Option<&str>) -> Result<String, ApiError> {
    let cfg = desk.config();
    let project = require_work_project(&cfg, project_id)?;
    if project.redmine {
        let Some(key) = task_key else { return Ok("S.L.V.S.".into()) };
        let id = parse_id(key)?;
        let title = get_task(desk, id, false).await.ok().map(|t| t.summary.title).unwrap_or_default();
        return Ok(format!("#{key} {title}").trim().to_string());
    }
    let Some(key) = task_key else { return Ok(project.name.clone()) };
    let title = get_work_task(desk, project, key, false).await.ok().map(|t| t.task.title).unwrap_or_else(|| key.to_string());
    Ok(format!("{} · {title}", project.name))
}

/// Настройка сессии проекта + папка вложений.
pub(crate) fn session_setup(desk: &Desk, project_id: &str) -> Result<crate::claude_api::SessionSetup, ApiError> {
    let mut setup = claude_setup(&desk.config(), project_id)?;
    // Доски agtx больше нет, а её MCP мог остаться у владельца глобально: его инструментов нет вовсе.
    setup.disallowed_tools.push("mcp__agtx".into());
    // ClickHouse, Postgres и Grafana прода — сессиям проектов с `prodMcp` (и координатору, и задачам).
    if let Some(m) = desk.prod_mcp.get(project_id) {
        m.apply(&mut setup);
    }
    // Свои MCP проекта (владелец и куратор) — только сессиям этого проекта.
    desk.project_mcp.apply(project_id, &mut setup);
    // Поиск в интернете и чтение страниц — всем сессиям и любой модели.
    desk.web_mcp.apply(&mut setup, &desk.board.base_url(&desk.config()));
    // Показать владельцу картинку или файл (`shared_files.rs`): MCP `slvs` с токеном чата проекта.
    // У куратора и агентов доски его заменяет MCP доски (там те же инструменты).
    match desk.board.chat_mcp_config(&desk.config(), project_id) {
        Ok(file) => {
            setup.mcp_configs.push(file);
            setup.allowed_tools.extend(crate::shared_files::TOOLS.map(String::from));
            // Секретный файл: только карточка владельцу, значения модель не видит — без запроса разрешения.
            setup.allowed_tools.push(format!("mcp__slvs__{}", crate::secret_files::TOOL));
            let line = crate::secret_files::PROMPT_LINE;
            setup.append = if setup.append.is_empty() { line.into() } else { format!("{}\n{line}", setup.append) };
            // Своя доска: обычный чат (задача Redmine у Bothub, задача проекта) видит её и заводит
            // задачи в Backlog (`board/mcp.rs`, `chat_tools`); у куратора и агентов — свой MCP.
            if desk.config().project(project_id).is_some_and(|p| p.redmine) {
                setup.allowed_tools.push("mcp__slvs__create_task_note".into());
            }
            if let Some(ctx) = crate::board::project_ctx(&desk.config(), project_id) {
                setup.allowed_tools.extend(crate::board::mcp::CHAT_BOARD_TOOLS.map(|t| format!("mcp__slvs__{t}")));
                let line = crate::board::prompts::chat_board_line(&ctx);
                setup.append = if setup.append.is_empty() { line } else { format!("{}\n{line}", setup.append) };
            }
        }
        Err(e) => tracing::warn!("MCP slvs чата {project_id}: {e:#}"),
    }
    if !setup.append.contains("mcp__slvs__show_image") {
        let line = crate::shared_files::PROMPT_LINE;
        setup.append = if setup.append.is_empty() { line.into() } else { format!("{}\n{line}", setup.append) };
    }
    // Библиотека разрешений проекта: инструменты без путей и команд — в allowedTools (`permit_library/`).
    crate::board::permit_library::extend_allowed(desk, project_id, &mut setup.allowed_tools);
    // Задача Redmine целиком и свежая (`redmine_brief.rs`) — всем сессиям проекта с Redmine, только чтение.
    if crate::redmine_brief::enabled(desk, project_id) {
        setup.allowed_tools.push(crate::redmine_brief::TOOL.into());
        // Статус и новая задача — только карточка владельцу, поэтому без запроса разрешения.
        setup.allowed_tools.extend(crate::redmine_actions::TOOLS.iter().chain(crate::ext::TOOLS).map(|t| format!("mcp__slvs__{t}")));
    }
    let uploads = ensure_uploads_dir(&desk.paths.data_dir, project_id).map_err(anyhow::Error::from)?;
    setup.additional_directories.push(uploads.to_string_lossy().into_owned());
    Ok(setup)
}

pub(crate) fn launch(desk: &Desk, project_id: &str) -> Result<ClaudeLaunch, ApiError> {
    let t = cliproxy_target(&*desk.env)?;
    Ok(ClaudeLaunch {
        base_url: t.base_url,
        auth_token: t.token,
        executable: desk.config().claude.executable.clone(),
        default_model: desk.config().default_model(project_id),
    })
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CreateBody {
    project_id: Option<String>,
    task_key: Option<String>,
    task_id: Option<i64>,
    resume: Option<String>,
    permission_mode: Option<PermissionMode>,
    model: Option<String>,
}

async fn create_session(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let body: CreateBody = body_json(&body)?;
    let project_id = body.project_id.unwrap_or_else(|| desk.config().default_project_id().into());
    let task_key = body.task_key.or(body.task_id.filter(|i| *i != 0).map(|i| i.to_string()));
    let backend = desk.claude();
    let resume = body.resume.filter(|r| !r.is_empty());
    // Проект со своей доской: чат проекта один — куратор. Новый чат проекта или продолжение
    // куратора поднимают его; старый чат проекта не продолжается вторым собеседником — его
    // можно прочитать, удалить или «Сделать куратором» в «Чатах проекта».
    // Чат задачи доски (в том числе «Продолжить» после лимита) — только через доску: с MCP доски,
    // в worktree задачи. Ключ страницы «Задачи» (`agtx:<id>`) у задачи своей доски — тоже сюда:
    // второй сессии у задачи не бывает.
    let board_task = crate::board::native(&desk.config(), &project_id).then(|| crate::board::session::board_task_of_key(&desk, &project_id, task_key.as_deref())).flatten();
    if let Some(id) = board_task {
        let ctx = crate::board::engine::ctx(&desk, &project_id).map_err(ApiError::with_status(400))?;
        // Задача в Backlog, которая ещё не запускалась: первое сообщение в её чате поднимает её
        // агента (worktree, сессия), фаза не меняется — задача остаётся в Backlog.
        desk.board.task(&project_id, &id).map_err(ApiError::with_status(404))?;
        let state = crate::board::engine::ensure_task_session(&desk, &ctx, &id).await.map_err(ApiError::with_status(400))?;
        return ok_json(state);
    }
    if task_key.is_none() && crate::board::native(&desk.config(), &project_id) {
        crate::board::session::adopt_stored_curator(&desk, &project_id);
        let cur = desk.board.get(&project_id).curator.clone();
        let live_sdk = crate::board::session::alive(&desk, cur.session_id.as_deref()).and_then(|s| s.sdk_session_id);
        let is_curator = |r: &str| cur.sdk_session_id.as_deref() == Some(r) || live_sdk.as_deref() == Some(r);
        if let Some(r) = resume.as_deref().filter(|r| !is_curator(r)) {
            // Чат задачи доски (открыт из карточки) — продолжает агента задачи.
            let b = desk.board.get(&project_id);
            if let Some(t) = b.tasks.iter().find(|t| t.sdk_session_id.as_deref() == Some(r)) {
                let ctx = crate::board::engine::ctx(&desk, &project_id).map_err(ApiError::with_status(400))?;
                let state = crate::board::engine::ensure_task_session(&desk, &ctx, &t.id).await.map_err(ApiError::with_status(400))?;
                return ok_json(state);
            }
            if backend.find_stored_session(r).is_some_and(|s| crate::board::session::task_of_key(s.task_key.as_deref()).is_none()) {
                return Err(ApiError::new(
                    409,
                    "У проекта один чат — куратор. Старый чат можно прочитать, удалить или сделать куратором в «Чатах проекта».",
                ));
            }
        }
        if resume.as_deref().is_none_or(is_curator) {
            let state = crate::board::session::ensure_curator_ui(&desk, &project_id, body.model.filter(|m| !m.is_empty()))
                .await
                .map_err(ApiError::with_status(400))?;
            if let Some(mode) = body.permission_mode {
                let _ = backend.set_mode(&state.id, mode).await;
            }
            return ok_json(backend.session(&state.id).unwrap_or(state));
        }
    }
    if let Some(r) = &resume {
        // Одна и та же сессия не должна крутиться в двух процессах.
        if let Some(running) = backend.active_sessions(None, TaskFilter::Any).into_iter().find(|s| s.sdk_session_id.as_deref() == Some(r)) {
            return ok_json(running);
        }
    }
    // Модель: выбранная явно; иначе последняя модель этого разговора, иначе последняя модель
    // чатов проекта — не модель по умолчанию (правило «брать последнюю»).
    let model = body
        .model
        .clone()
        .filter(|m| !m.is_empty())
        .or_else(|| desk.last_models.for_sdk(resume.as_deref()))
        .or_else(|| desk.last_models.for_scope(&project_id, "default"));
    let resume_sdk = resume.clone();
    let stored = resume.as_deref().and_then(|r| backend.find_stored_session(r));
    let coordinator = stored.as_ref().and_then(|s| s.coordinator).unwrap_or(false);
    let mut setup = session_setup(&desk, &project_id)?;
    // Без ключа CLIProxy сессия не стартует — не читаем историю зря.
    let launch = launch(&desk, &project_id)?;
    let cwd = setup.cwd.clone();
    let started = std::time::Instant::now();
    // История (транскрипт с диска) и заголовок (задача из Redmine/заметок) — параллельно.
    let history = async {
        let Some(r) = &resume else { return (vec![], 0) };
        let cwd = stored.as_ref().and_then(|s| s.cwd.clone()).unwrap_or_else(|| cwd.clone());
        let items = backend.load_history(r, &cwd).await.unwrap_or_default();
        (items, started.elapsed().as_millis())
    };
    let title = async {
        let t = session_title(&desk, &project_id, task_key.as_deref()).await;
        (t, started.elapsed().as_millis())
    };
    // Задача Redmine (описание, комментарии) — в системный промпт при каждом запуске, и при `--resume`.
    // План обычного чата (`board/chat_plan.rs`): MCP `slvs` с ключом задачи чата.
    crate::board::chat_plan::apply(&desk, &project_id, task_key.as_deref(), &mut setup);
    let redmine = crate::redmine_brief::apply(&desk, &project_id, task_key.as_deref(), &mut setup);
    let ((history, history_ms), (title, title_ms), redmine_note) = tokio::join!(history, title, redmine);
    let title = title?;
    let items = history.len();
    let spawn_from = std::time::Instant::now();
    let state: SessionState = backend
        .create_session(CreateSession {
            project_id,
            task_key,
            coordinator,
            title,
            resume,
            permission_mode: body.permission_mode,
            model: model.clone(),
            history,
            setup,
            launch,
        })
        .await?;
    desk.last_models.record(state.sdk_session_id.as_deref().or(resume_sdk.as_deref()), &state.project_id, crate::last_model::role_key(&state), model.as_deref(), "start");
    crate::redmine_brief::notify(&desk, &state.id, redmine_note).await;
    tracing::debug!(
        target: "desk_server::timing",
        "сессия {}: история {items} эл. {history_ms} мс, заголовок {title_ms} мс, запуск {} мс",
        state.id,
        spawn_from.elapsed().as_millis()
    );
    ok_json(state)
}

async fn session_stream(State(desk): State<AppState>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let rx = desk.claude().subscribe(&id)?;
    let stream = UnboundedReceiverStream::new(rx).filter_map(|e| async move { Some(Ok::<_, Infallible>(Event::default().data(serde_json::to_string(&e).ok()?))) });
    Ok(Sse::new(stream).keep_alive(keep_alive()).into_response())
}

/// Старые элементы ленты: `?before=<id элемента>&limit=<n>` (по умолчанию 100, не больше 500).
async fn session_items(State(desk): State<AppState>, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let Some(before) = q.get("before").filter(|b| !b.is_empty()) else { return Err(ApiError::new(400, "Нужен before")) };
    let limit = q.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(100).clamp(1, 500);
    ok_json(desk.claude().items_before(&id, before, limit)?)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MessageBody {
    /// Разовое «Всё равно отправить», когда Claude остановлен на пороге лимита.
    #[serde(default)]
    override_claude_stop: Option<bool>,
    text: Option<String>,
    with_context: Option<bool>,
    attachments: Option<Vec<IncomingAttachment>>,
    /// Вложения, загруженные заранее пачками (`POST /api/claude/uploads/:pid`): их ссылки.
    #[serde(default)]
    uploaded: Option<Vec<String>>,
}

/// Последнее состояние задачи, приложенное к сообщению разговора (ключ — разговор Claude Code:
/// `sdkSessionId`, а до первого ответа — id сессии), как хэш текста.
static CONTEXT_SENT: std::sync::LazyLock<std::sync::Mutex<HashMap<String, u64>>> = std::sync::LazyLock::new(Default::default);

/// Состояние задачи к сообщению — только если в этом разговоре оно ещё не уходило или изменилось.
pub(super) fn context_if_changed(key: &str, text: String) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    let hash = h.finish();
    let mut sent = CONTEXT_SENT.lock().unwrap_or_else(|e| e.into_inner());
    if sent.get(key) == Some(&hash) {
        return None;
    }
    if sent.len() > 2000 {
        sent.clear();
    }
    sent.insert(key.to_string(), hash);
    Some(text)
}

async fn session_message(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let backend = desk.claude();
    let body: MessageBody = body_json(&body)?;
    let state = backend.session(&id);
    // Чат куратора, чья сессия закрыта: сообщение поднимает куратора (`--resume` или новый разговор
    // с передачей дел) и уходит ему; ответ называет новую сессию — панель переходит на неё.
    let state = match crate::board::session::revive_curator(&desk, &id, state.as_ref()).await {
        Some(revived) => revived.map_err(|e| ApiError::new(500, format!("Куратор не поднялся: {e:#}")))?,
        None => state.ok_or(ClaudeError::SessionNotFound)?,
    };
    let text = body.text.as_deref().unwrap_or("").trim().to_string();
    let attachments = body.attachments.unwrap_or_default();
    let uploaded = body.uploaded.unwrap_or_default();
    if text.is_empty() && attachments.is_empty() && uploaded.is_empty() {
        return Err(ApiError::new(400, "Пустое сообщение"));
    }
    let mut context = None;
    if body.with_context == Some(true) {
        if let Some(key) = state.task_key.as_ref().filter(|k| !k.starts_with("board:")) {
            let cfg = desk.config();
            let project = require_work_project(&cfg, &state.project_id)?;
            let fresh = if project.redmine {
                task_context(&get_task(&desk, parse_id(key)?, false).await?.summary)
            } else {
                work_task_context(project, &get_work_task(&desk, project, key, false).await?.task)
            };
            // Агент уже видел это состояние в этом разговоре — не повторяем (токены).
            context = context_if_changed(state.sdk_session_id.as_deref().unwrap_or(&state.id), fresh);
        }
    }
    if attachments.len() + uploaded.len() > crate::uploads::MAX_MESSAGE_FILES {
        return Err(ApiError::new(400, format!("Не больше {} файлов в сообщении", crate::uploads::MAX_MESSAGE_FILES)));
    }
    let mut saved = crate::uploads::load_uploaded(&desk.paths.data_dir, &state.project_id, &uploaded).map_err(ApiError::with_status(400))?;
    saved.extend(save_attachments(&desk.paths.data_dir, &state.project_id, &attachments).map_err(ApiError::with_status(400))?);
    crate::uploads::cap_inline(&mut saved);
    let lines = attachment_lines(&saved);
    let prompt = [context.clone().unwrap_or_default(), text.clone(), lines].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    let message = OutgoingMessage {
        display_text: text,
        with_context: context.is_some(),
        prompt,
        images: saved.iter().filter_map(|a| a.inline.clone()).collect(),
        attachments: saved.iter().map(|a| a.attachment.clone()).collect(),
    };
    // Сессия на запасной модели, а своя снова доступна — вернуть до хода (`failover.rs`).
    desk.failover.before_send(crate::failover_desk::DeskFailoverEnv::shared(&desk), &state).await;
    let state = backend.session(&state.id).unwrap_or(state);
    // Лимит Claude на пороге (`claude_stop/`): ход не начинается, сообщение — в очередь до сброса.
    if crate::claude_stop_desk::gate_message(&desk, &state, &message, body.override_claude_stop == Some(true)).await? {
        return ok_json(json!({ "ok": true, "sessionId": state.id }));
    }
    // Куратор и агент доски: план в начало хода, передача дел после разрыва (`board::memory`);
    // куратору — активный режим уступает владельцу, новая часть разговора, ответ на вопрос по пункту.
    let (id, message) = crate::board::session::owner_message(&desk, &state, message).await;
    backend.send(&id, message).await?;
    // Владелец написал агенту задачи своей доски — заметка куратору.
    if let Some(task) = crate::board::session::task_of_key(state.task_key.as_deref()) {
        crate::board::engine::mirror_owner(&desk, &state.project_id, task, &body.text.clone().unwrap_or_default()).await;
    }
    // Куда ушло сообщение: у куратора это может быть другая сессия (подъём закрытого, новая часть
    // разговора) — панель переходит на неё.
    ok_json(json!({ "ok": true, "sessionId": id }))
}

/// Поднять закрытую сессию для продолжения после сброса лимита (как «Продолжить» в списке сессий).
pub async fn reopen_session(
    desk: &Arc<Desk>,
    project_id: &str,
    task_key: Option<String>,
    resume: &str,
    model: Option<String>,
    permission_mode: Option<PermissionMode>,
) -> anyhow::Result<String> {
    let body = json!({ "projectId": project_id, "taskKey": task_key, "resume": resume, "model": model, "permissionMode": permission_mode });
    let res = create_session(State(desk.clone()), Bytes::from(body.to_string())).await.map_err(|e| anyhow::anyhow!("{}", e.body))?;
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await?;
    let state: SessionState = serde_json::from_slice(&bytes)?;
    Ok(state.id)
}

/// Открытая сессия; нет её — 404 «сессия не найдена».
fn open_session(desk: &Desk, id: &str) -> Result<SessionState, ApiError> {
    desk.claude().session(id).ok_or_else(|| ClaudeError::SessionNotFound.into())
}

async fn session_permission(State(desk): State<AppState>, Path((id, request_id)): Path<(String, String)>, body: Bytes) -> ApiResult {
    let backend = desk.claude();
    open_session(&desk, &id)?;
    let answer: PermissionAnswer = body_json(&body)?;
    // Тот же запрос, что в уведомлениях и «Ждут решения»: первый ответ решает, повторный ничего не делает.
    if let Some(Ok(reply)) = crate::approvals::answer_from_chat(&desk, &request_id, answer.clone()).await {
        return ok_json(reply);
    }
    backend.answer(&id, &request_id, answer).await?;
    ok_true()
}

async fn session_interrupt(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    desk.claude().interrupt(&id).await?;
    ok_true()
}

#[derive(Deserialize)]
struct ModeBody {
    mode: PermissionMode,
}

async fn session_mode(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let backend = desk.claude();
    open_session(&desk, &id)?;
    let ModeBody { mode } = body_json(&body)?;
    backend.set_mode(&id, mode).await?;
    ok_true()
}

#[derive(Deserialize)]
struct ModelBody {
    model: Option<String>,
}

/// Сменить модель открытой сессии (control request `set_model`); пусто — модель по умолчанию.
async fn session_model(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let backend = desk.claude();
    let state = open_session(&desk, &id)?;
    let ModelBody { model } = body_json(&body)?;
    let model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).or_else(|| desk.config().default_model(&state.project_id));
    let role = crate::failover::role_of(&state);
    // Через границу подписки относительно модели запуска процесса — перезапуск с `--resume` на новой
    // модели: `set_model` оставил бы слоты окружения прежними, а алиас (`opus`) слот разрешил бы в
    // прежнюю модель (`ANTHROPIC_DEFAULT_OPUS_MODEL=cursor/…`). Посреди хода — как раньше, со строкой.
    let restart = crate::failover::needs_restart(&state, state.model.as_deref(), model.as_deref())
        && state.status == crate::claude_api::SessionStatus::Idle
        && (state.sdk_session_id.is_some() || role != crate::failover::Role::Default);
    let new_id = if restart {
        let env = crate::failover_desk::DeskFailoverEnv::shared(&desk);
        let new_id = env.restart(&state, role, model.clone(), false).await.map_err(|e| ApiError::new(500, format!("Не перезапустить на {}: {e:#}", model.as_deref().unwrap_or("модели по умолчанию"))))?;
        let _ = backend.post_notice(&new_id, &format!("Модель сменена на {}: сессия перезапущена с тем же разговором под новую модель", model.as_deref().unwrap_or("по умолчанию"))).await;
        new_id
    } else {
        backend.set_model(&id, model.clone()).await?;
        id.clone()
    };
    // Модель куратора — та, что выбрал владелец: на ней же он поднимется после перезапуска панели.
    if state.coordinator && crate::board::native(&desk.config(), &state.project_id) {
        let _ = desk.board.update(&state.project_id, |b| {
            if b.curator.session_id.as_deref() == Some(id.as_str()) || b.curator.session_id.as_deref() == Some(new_id.as_str()) {
                b.curator.model = model.clone();
            }
        });
    }
    crate::board::memory::mark_session(&desk, &state, &format!("модель сменена владельцем: {} → {}", state.model.as_deref().unwrap_or("по умолчанию"), model.as_deref().unwrap_or("по умолчанию")));
    desk.last_models.record(state.sdk_session_id.as_deref(), &state.project_id, crate::last_model::role_key(&state), model.as_deref(), "owner");
    desk.failover.record_change(&state, state.model.as_deref(), model.as_deref(), "owner", "владелец выбрал модель");
    desk.claude_stop.touched(&id, state.sdk_session_id.as_deref()).await;
    // Владелец выбрал модель сам: возвращать на прежнюю автоматически больше не нужно.
    desk.failover.forget(&id);
    ok_json(json!({ "ok": true, "id": new_id, "restarted": restart }))
}

#[derive(Deserialize, Default)]
struct RewindBody {
    /// Текст последнего сообщения в ленте панели: в транскрипте другой — ничего не трогать.
    text: Option<String>,
}

/// `POST /api/claude/sessions/:id/rewind {text}` — убрать последнее сообщение владельца и ответ на
/// него («Удалить», и «Изменить» перед отправкой исправленного): транскрипт обрезается по этому
/// сообщению, сессия перезапускается с `--resume` на обрезанном — его нет ни в ленте, ни у модели.
/// Ответ — новая сессия (`id`) и убранный пузырь (`removed`).
async fn session_rewind(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let state = open_session(&desk, &id)?;
    if state.status != crate::claude_api::SessionStatus::Idle {
        return Err(ApiError::new(409, "Идёт ход — изменить или удалить сообщение можно, когда модель ответит"));
    }
    let sdk = state.sdk_session_id.clone().ok_or_else(|| ApiError::new(409, "Разговор ещё не записан — убирать нечего"))?;
    let body: RewindBody = if body.is_empty() { RewindBody::default() } else { body_json(&body)? };
    let removed = desk
        .claude()
        .rewind_last_message(&sdk, &state.cwd, body.text.as_deref())
        .await
        .map_err(|e| ApiError::new(409, format!("Сообщение не убрать: {e}")))?;
    // Состояние задачи, ушедшее с убранным сообщением, при следующем снова приложится.
    CONTEXT_SENT.lock().unwrap_or_else(|e| e.into_inner()).remove(&sdk);
    let st = crate::project_mcp::ops::restart_session_why(&desk, &id, "владелец убрал своё последнее сообщение")
        .await
        .map_err(|e| ApiError::new(500, format!("Сообщение убрано, но сессия не перезапустилась: {e:#}")))?;
    // Куратор и агент доски: убранного нет и в передаче дел, перезапуск — не разрыв разговора.
    if let crate::claude_api::ChatItem::User { text, .. } = &removed {
        crate::board::memory::after_rewind(&desk, &st, text);
    }
    tracing::info!("сессия {id}: последнее сообщение владельца убрано, перезапуск → {}", st.id);
    ok_json(json!({ "ok": true, "id": st.id, "removed": removed }))
}

/// `GET /api/claude/sessions/:id/model-lock` — «модель закреплена» (автоматических возвратов нет).
async fn session_model_lock(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let state = open_session(&desk, &id)?;
    ok_json(json!({ "locked": desk.failover.is_pinned(&state) }))
}

/// `POST /api/claude/sessions/:id/model-lock {locked}`.
async fn session_model_lock_set(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let state = open_session(&desk, &id)?;
    let v: Value = body_json(&body)?;
    let locked = v.get("locked").and_then(Value::as_bool).unwrap_or(true);
    desk.failover.set_pinned(&state, locked);
    let text = if locked { "Модель закреплена: сама не меняется (кроме переключения при сбое её провайдера)." } else { "Модель больше не закреплена: после переключения вернётся на свою, когда та подтвердит доступность." };
    let _ = desk.claude().post_notice(&id, text).await;
    ok_json(json!({ "locked": locked }))
}

/// Модели для выбора: что отдаёт CLIProxy + `claude.models`; `default` — по проекту.
async fn claude_models(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let project_id = q.get("project").cloned().unwrap_or_else(|| desk.config().default_project_id().into());
    // `all=1` — без отбора Cursor: выбор быстрой модели, где нужны и мелкие быстрые (`-none`, `mini`).
    let mut info = if q.get("all").is_some_and(|v| v == "1") {
        desk.models.get(desk.env.clone(), desk.config().claude.models.clone(), is_fresh(&q)).await?
    } else {
        crate::models::model_list(&desk, is_fresh(&q)).await?
    };
    info.default_model = desk.config().default_model(&project_id);
    desk.provider_health.annotate(&mut info.models);
    desk.failover.annotate(&mut info.models);
    // Выбор модели нового чата — по умолчанию последняя модель чатов проекта.
    let mut v = serde_json::to_value(&info).map_err(anyhow::Error::from)?;
    v["lastModel"] = json!(desk.last_models.for_scope(&project_id, "default"));
    ok_json(v)
}

async fn session_delete(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let sdk = desk.claude().session(&id).and_then(|s| s.sdk_session_id);
    desk.claude_stop.touched(&id, sdk.as_deref()).await;
    desk.claude().close_session(&id).await;
    ok_true()
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/claude/sessions", get(claude_sessions).post(create_session))
        .route("/api/claude/sessions/{id}", delete(session_delete))
        .route("/api/claude/sessions/{id}/stream", get(session_stream))
        .route("/api/claude/sessions/{id}/items", get(session_items))
        .route("/api/claude/sessions/{id}/message", post(session_message))
        .route("/api/claude/sessions/{id}/permission/{request_id}", post(session_permission))
        .route("/api/claude/sessions/{id}/interrupt", post(session_interrupt))
        .route("/api/claude/sessions/{id}/mode", post(session_mode))
        .route("/api/claude/sessions/{id}/model", post(session_model))
        .route("/api/claude/sessions/{id}/model-lock", get(session_model_lock).post(session_model_lock_set))
        .route("/api/claude/sessions/{id}/rewind", post(session_rewind))
        .route("/api/claude/sessions/{id}/restart", post(crate::project_mcp::ops::route_restart))
        .route("/api/claude/models", get(claude_models))
        .route("/api/claude/busy", get(crate::busy::route))
        .route("/api/claude/stop", get(crate::claude_stop_desk::status_route))
        .route("/api/claude/stop/accounts/{id}", post(crate::claude_stop_desk::account_route))
        .route("/api/claude/stop/sessions/{id}", post(crate::claude_stop_desk::session_route))
        .route("/api/models/usage", get(crate::model_usage::usage_route))
        .route("/api/models/fallback", get(crate::failover_desk::view_route).post(crate::failover_desk::set_route))
        .route("/api/models/fallback/paid", post(crate::failover_desk::paid_route))
}
