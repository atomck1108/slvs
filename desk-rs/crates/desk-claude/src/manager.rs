//! Менеджер сессий (функции `createSession`, `activeSessions`, `closeSession` … из claude.ts
//! и маршруты `/api/claude/*` из app.ts без HTTP).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context};
use tokio::sync::broadcast;

use crate::history::{claude_config_dir, load_history_cached, HistoryCache};
use crate::host::ClaudeHost;
use crate::rules::PermissionRules;
use crate::session::{DeskSession, EnvSource, Launch, SessionOptions, Shared, UserInput};
use crate::setup::ClaudeSetup;
use crate::store::SessionStore;
use crate::types::{
    ChatItem, IncomingAttachment, ManagerEvent, PermissionAnswer, PermissionModeName, SessionEvent, SessionState, SessionStatus,
    SessionsForContext, StoredSession,
};
use crate::uploads::Uploads;

/// Простаивающие сессии без открытых вкладок закрываются через 3 часа.
pub const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(3 * 60 * 60);
/// Как часто проверять простой.
pub const IDLE_CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// Как часто время концов ходов уходит в `sessions.json` ([`SessionStore::flush`]).
pub const STORE_FLUSH_EVERY: Duration = Duration::from_secs(30);

/// Папка данных панели: `DESK_DATA_DIR` или `<appData>/slvs` (сервер передаёт свою, `desk_server::config::data_dir`).
pub fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("DESK_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let base = if cfg!(target_os = "linux") {
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"))
    } else {
        dirs::config_dir().unwrap_or_default()
    };
    base.join("slvs")
}

/// Бинарник `claude`: `CLAUDE_PATH`, иначе `PATH` (на Windows с `PATHEXT`), иначе установка
/// по умолчанию (`~/.local/bin`, `~/.claude/local`); не нашли — просто `claude`.
pub fn find_claude() -> PathBuf {
    if let Some(p) = std::env::var_os("CLAUDE_PATH").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    search_claude().unwrap_or_else(|| PathBuf::from("claude"))
}

/// Идёт установка Claude Code (мастер панели): ошибка «нет Claude Code» просит подождать.
pub static CLAUDE_INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Бинарник для новой сессии: заданный, если он есть; иначе — поиск заново (Claude Code поставили
/// после старта панели или `CLAUDE_PATH` устарел). Не нашли и так — ошибка с подсказкой, что делать.
pub fn usable_claude(chosen: &Path) -> anyhow::Result<PathBuf> {
    pick_claude(chosen, claude_present, search_claude).ok_or_else(|| {
        if CLAUDE_INSTALLING.load(std::sync::atomic::Ordering::Relaxed) {
            anyhow::anyhow!("Claude Code не установлен — идёт установка (Настройки → Программы), повторите через минуту")
        } else {
            anyhow::anyhow!(
                "Claude Code не установлен (не найден {}) — Настройки → Программы → «Поставить недостающее»",
                chosen.display()
            )
        }
    })
}

/// Сохранённый путь, если он есть, иначе найденный заново; `None` — нет нигде.
fn pick_claude(chosen: &Path, present: impl Fn(&Path) -> bool, search: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if present(chosen) {
        return Some(chosen.to_path_buf());
    }
    search()
}

/// Путь — файл (на Windows и с `PATHEXT`); голое имя — есть в `PATH`.
fn claude_present(p: &Path) -> bool {
    crate::command::which(p.as_os_str()).is_some()
}

/// `claude` в `PATH` и местах установки по умолчанию, без `CLAUDE_PATH`.
pub fn search_claude() -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into());
        std::iter::once("claude.exe".to_string())
            .chain(exts.split(';').filter(|e| !e.is_empty()).map(|e| format!("claude{}", e.to_lowercase())))
            .collect()
    } else {
        vec!["claude".into()]
    };
    let home = dirs::home_dir().unwrap_or_default();
    let dirs_to_try = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain([home.join(".local").join("bin"), home.join(".claude").join("local")]);
    for dir in dirs_to_try {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct ManagerConfig {
    /// `DATA_DIR`: sessions.json, permissions.json, uploads/.
    pub data_dir: PathBuf,
    /// Бинарник `claude` (`config.claude.executable`, `CLAUDE_PATH`).
    pub executable: PathBuf,
    /// `config.claude.model`.
    pub default_model: Option<String>,
    pub env: EnvSource,
    /// Папка Claude Code с транскриптами (`~/.claude`).
    pub claude_config_dir: PathBuf,
    /// `loopGuard` конфига панели: когда прерывать ход, в котором модель повторяет одно и то же.
    pub loop_guard: crate::loop_guard::LoopGuardConfig,
    /// `chat.sendDuringTurn`: сообщение во время хода — сразу в CLI или в очередь панели.
    pub send_during_turn: crate::types::SendDuringTurn,
    /// Повторов CLI с 5xx/429, после которых панели сообщается повод сменить модель (`crate::failover`).
    pub failover_retries: u64,
    /// Пределы запроса провайдеров (`board.context.requestLimits`) и окна моделей: перед `--resume`
    /// большой разговор начинается заново с передачей дел (`crate::oversize`).
    pub context_limits: crate::oversize::ContextLimits,
}

impl ManagerConfig {
    /// По умолчанию — как в TS: `DESK_DATA_DIR`, `CLAUDE_PATH` (иначе `claude` из PATH), CLIProxy.
    pub fn from_env() -> Self {
        Self {
            data_dir: default_data_dir(),
            executable: find_claude(),
            default_model: None,
            env: EnvSource::CliProxy,
            claude_config_dir: claude_config_dir(),
            loop_guard: Default::default(),
            send_during_turn: Default::default(),
            failover_retries: crate::failover::DEFAULT_RETRIES,
            context_limits: Default::default(),
        }
    }
}

/// Запрос на новую сессию или продолжение (`POST /api/claude/sessions`).
#[derive(Debug, Clone, Default)]
pub struct CreateSession {
    pub project_id: String,
    pub task_key: Option<String>,
    /// Координатор доски (прежние сессии); `None` — взять из sessions.json при продолжении.
    pub coordinator: Option<bool>,
    pub title: String,
    pub resume: Option<String>,
    pub permission_mode: Option<PermissionModeName>,
    pub model: Option<String>,
    /// История чата; `None` при продолжении — прочитать из транскрипта.
    pub history: Option<Vec<ChatItem>>,
    /// Готовая настройка проекта; `None` — спросить [`ClaudeHost::claude_setup`].
    pub setup: Option<ClaudeSetup>,
    /// Бинарник, окружение и модель для этой сессии; пустое — из [`ManagerConfig`].
    pub launch: Launch,
    /// Передача дел в начало первого сообщения (новый разговор вместо слишком большого).
    pub handoff: Option<String>,
}

pub struct SessionManager {
    shared: Arc<Shared>,
    claude_config_dir: PathBuf,
    sessions: Mutex<HashMap<String, Arc<DeskSession>>>,
    /// Разобранные транскрипты: повторное продолжение сессии не читает файл заново.
    history_cache: Arc<HistoryCache>,
    /// Продолжения идут по одному: два одновременных «продолжить» (окно и телефон, автопродолжение
    /// после сброса лимита) иначе оба проходят проверку и поднимают два процесса на один разговор.
    resume_lock: tokio::sync::Mutex<()>,
}

impl SessionManager {
    pub fn new(config: ManagerConfig, host: Arc<dyn ClaudeHost>) -> Arc<Self> {
        let (events, _) = broadcast::channel(256);
        let shared = Arc::new(Shared {
            executable: config.executable,
            default_model: config.default_model,
            env: config.env,
            store: SessionStore::new(config.data_dir.join("sessions.json")),
            rules: PermissionRules::new(config.data_dir.join("permissions.json")),
            uploads: Uploads::new(config.data_dir.join("uploads")),
            host,
            events,
            logs_dir: Some(config.data_dir.join("logs").join("sessions")),
            loop_guard: config.loop_guard,
            queue_during_turn: std::sync::atomic::AtomicBool::new(config.send_during_turn == crate::types::SendDuringTurn::Queue),
            live_sdk: Default::default(),
            failover_retries: config.failover_retries,
            context_limits: config.context_limits,
        });
        Arc::new(Self {
            shared,
            claude_config_dir: config.claude_config_dir,
            sessions: Mutex::new(HashMap::new()),
            history_cache: Arc::new(HistoryCache::new()),
            resume_lock: tokio::sync::Mutex::new(()),
        })
    }

    /// События для всей панели: `sessions-changed`, `tasks-changed`, push «Claude ждёт».
    pub fn events(&self) -> broadcast::Receiver<ManagerEvent> {
        self.shared.events.subscribe()
    }

    pub fn store(&self) -> &SessionStore {
        &self.shared.store
    }

    pub fn rules(&self) -> &PermissionRules {
        &self.shared.rules
    }

    pub fn uploads(&self) -> &Uploads {
        &self.shared.uploads
    }

    fn bus(&self, event: ManagerEvent) {
        let _ = self.shared.events.send(event);
    }

    /// Новая сессия или продолжение прошлой. Уже открытая сессия с тем же `resume` возвращается как есть.
    pub async fn create(&self, req: CreateSession) -> anyhow::Result<SessionState> {
        let started = std::time::Instant::now();
        // Одна и та же сессия не должна крутиться в двух процессах — в том числе когда CLI после
        // `--resume` выдал новый id, а «продолжить» пришло по старому. Проверка — до чтения
        // транскрипта и ещё раз под замком перед запуском.
        if let Some(running) = req.resume.as_deref().and_then(|r| self.running_with(r)) {
            return Ok(running);
        }
        let stored = req.resume.as_deref().and_then(|r| self.shared.store.find(r));
        let coordinator = req.coordinator.or(stored.as_ref().and_then(|s| s.coordinator)).unwrap_or(false);
        let setup = match req.setup {
            Some(setup) => setup,
            None => self.shared.host.claude_setup(&req.project_id, coordinator)?,
        };
        let history = match (req.history, &req.resume) {
            (Some(h), _) => h,
            (None, Some(resume)) => {
                let cwd = stored.as_ref().and_then(|s| s.cwd.clone()).unwrap_or_else(|| setup.cwd.clone());
                self.history(resume, Some(&cwd)).await
            }
            (None, None) => Vec::new(),
        };
        // Перед `--resume`: разговор, который не пролезет в запрос провайдера (4 МиБ Cursor) или в
        // окно модели, не продолжается целиком — новый разговор с передачей дел.
        let mut resume = req.resume;
        let (mut handoff, mut rolled_from, mut rolled_why) = (None, None, None);
        if let Some(r) = resume.clone() {
            let model = req.model.clone().filter(|m| !m.is_empty()).or_else(|| req.launch.default_model.clone()).or_else(|| self.shared.default_model.clone());
            let cwd = stored.as_ref().and_then(|s| s.cwd.clone()).unwrap_or_else(|| setup.cwd.clone());
            // Поиск транскрипта (обход папок) и его размер (чтение JSONL целиком) — вне потоков tokio.
            let dir = self.claude_config_dir.clone();
            let id = r.clone();
            let size = tokio::task::spawn_blocking(move || {
                crate::history::find_transcript(&dir, &id, Some(&cwd)).and_then(|p| crate::oversize::transcript_size(&p))
            })
            .await
            .unwrap_or_default();
            if let Some(why) = size.as_ref().and_then(|size| self.shared.context_limits.preflight(model.as_deref(), size)) {
                tracing::info!("продолжение {r} на {model:?}: {why} — новый разговор с передачей дел");
                // Куратор и агент доски получают свою передачу дел (план, записи, доска) от панели.
                let board_task = req.task_key.as_deref().is_some_and(|k| k.starts_with("board:"));
                if !coordinator && !board_task {
                    handoff = Some(crate::oversize::handoff_text(Some(&r), &why, &history, self.shared.context_limits.handoff_tokens));
                }
                rolled_from = resume.take();
                rolled_why = Some(why);
            }
        }
        // Замок — только на проверку и запуск: чтение и размер транскрипта (сотни мс на большом
        // разговоре) у разных разговоров идут параллельно, кураторы проектов при старте панели не
        // ждут друг друга.
        let waited = std::time::Instant::now();
        let _guard = if resume.is_some() || rolled_from.is_some() { Some(self.resume_lock.lock().await) } else { None };
        let waited = waited.elapsed();
        if let Some(running) = resume.as_deref().or(rolled_from.as_deref()).and_then(|r| self.running_with(r)) {
            return Ok(running);
        }
        let session = DeskSession::start(
            self.shared.clone(),
            SessionOptions {
                project_id: req.project_id,
                task_key: req.task_key,
                coordinator,
                title: req.title,
                resume,
                permission_mode: req.permission_mode,
                model: req.model.filter(|m| !m.is_empty()),
                history,
                launch: req.launch,
                handoff: handoff.or(req.handoff),
                rolled_from,
                rolled_why,
            },
            setup,
        )?;
        let state = session.state();
        self.sessions.lock().unwrap().insert(session.id().to_string(), session);
        self.bus(ManagerEvent::SessionsChanged);
        let took = started.elapsed();
        if took > std::time::Duration::from_millis(500) {
            tracing::info!("сессия {}: создана за {} мс (из них ждала замок продолжения {} мс)", state.id, took.as_millis(), waited.as_millis());
        }
        Ok(state)
    }

    /// Живая сессия, продолжающая разговор `resume`.
    fn running_with(&self, resume: &str) -> Option<SessionState> {
        self.sessions.lock().unwrap().values().find(|s| s.continues(resume)).map(|s| s.state())
    }

    pub fn get(&self, id: &str) -> Option<Arc<DeskSession>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    fn require(&self, id: &str) -> anyhow::Result<Arc<DeskSession>> {
        self.get(id).ok_or_else(|| anyhow!("Сессия не найдена или уже закрыта"))
    }

    /// Открытые сессии; `None` в фильтре — не фильтровать (`task: Some(None)` — сессии без задачи).
    pub fn active(&self, project: Option<&str>, task: Option<Option<&str>>) -> Vec<SessionState> {
        let mut list: Vec<SessionState> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| s.state())
            .filter(|s| project.is_none_or(|p| s.project_id == p))
            .filter(|s| task.is_none_or(|t| s.task_key.as_deref() == t))
            .collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    /// `GET /api/claude/sessions?project=&task=`.
    pub fn sessions_for_context(&self, project: &str, task: Option<&str>) -> SessionsForContext {
        let active = self.active(Some(project), Some(task));
        let stored = self
            .shared
            .store
            .list(project, task)
            .into_iter()
            .filter(|s| !active.iter().any(|a| a.sdk_session_id.as_deref() == Some(s.sdk_session_id.as_str())))
            .collect();
        SessionsForContext { active, stored }
    }

    /// Снимок и события сессии (SSE). Отставший приёмник (`Lagged`) — подписаться заново.
    pub fn subscribe(&self, id: &str) -> anyhow::Result<(SessionEvent, broadcast::Receiver<SessionEvent>)> {
        Ok(self.require(id)?.subscribe())
    }

    /// `POST /api/claude/sessions/:id/message`: вложения сохраняются в папку проекта.
    pub fn send(&self, id: &str, text: &str, context: Option<&str>, attachments: &[IncomingAttachment]) -> anyhow::Result<()> {
        let session = self.require(id)?;
        let text = text.trim();
        if text.is_empty() && attachments.is_empty() {
            anyhow::bail!("Пустое сообщение");
        }
        let project = session.state().project_id;
        let saved = self.shared.uploads.save(&project, attachments)?;
        session.send(text, context, &saved)
    }

    /// Сообщение, уже собранное панелью (вложения сохранены, контекст приклеен).
    /// Сменить `chat.sendDuringTurn` на ходу (конфиг перечитан); действует на следующие сообщения.
    pub fn set_send_during_turn(&self, mode: crate::types::SendDuringTurn) {
        self.shared.queue_during_turn.store(mode == crate::types::SendDuringTurn::Queue, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn send_input(&self, id: &str, input: UserInput) -> anyhow::Result<()> {
        self.require(id)?.send_input(input)
    }

    /// Очистка контекста, см. [`DeskSession::begin_clear`], [`DeskSession::clear_context`], [`DeskSession::end_clear`].
    pub fn begin_clear(&self, id: &str) -> anyhow::Result<()> {
        self.require(id)?.begin_clear()
    }

    pub fn clear_context(&self, id: &str) -> anyhow::Result<()> {
        self.require(id)?.clear_context()
    }

    pub fn end_clear(&self, id: &str, handoff: Option<String>) -> anyhow::Result<()> {
        self.require(id)?.end_clear(handoff);
        Ok(())
    }

    /// Элементы ленты раньше `before` (догрузка при прокрутке вверх) и сколько ещё осталось раньше.
    pub fn items_before(&self, id: &str, before: &str, limit: usize) -> anyhow::Result<(Vec<ChatItem>, usize)> {
        Ok(self.require(id)?.items_before(before, limit))
    }

    /// Текст последнего ответа модели в ленте сессии.
    pub fn last_assistant_text(&self, id: &str) -> Option<String> {
        self.get(id)?.last_assistant_text()
    }

    /// Подписка одним каналом (снимок первым), см. [`DeskSession::subscribe_channel`].
    pub fn subscribe_channel(&self, id: &str) -> anyhow::Result<tokio::sync::mpsc::UnboundedReceiver<SessionEvent>> {
        Ok(self.require(id)?.subscribe_channel())
    }

    pub fn answer_permission(&self, id: &str, request_id: &str, answer: PermissionAnswer) -> anyhow::Result<()> {
        self.require(id)?.answer(request_id, answer)
    }

    pub async fn interrupt(&self, id: &str) -> anyhow::Result<()> {
        self.require(id)?.interrupt().await
    }

    pub async fn set_mode(&self, id: &str, mode: PermissionModeName) -> anyhow::Result<()> {
        self.require(id)?.set_mode(mode).await
    }

    pub async fn set_model(&self, id: &str, model: Option<String>) -> anyhow::Result<()> {
        self.require(id)?.set_model(model).await
    }

    /// Неотправленные сообщения очереди сессии (без снятия).
    pub fn queued(&self, id: &str) -> Option<UserInput> {
        self.get(id)?.queued_input()
    }

    /// «Стоп» владельца: оборванный так ход сам не продолжается.
    pub async fn interrupt_by_owner(&self, id: &str) -> anyhow::Result<()> {
        self.require(id)?.interrupt_by_owner().await
    }

    pub fn queue_remove(&self, id: &str, item_id: &str) -> anyhow::Result<()> {
        self.require(id)?.queue_remove(item_id)
    }

    pub fn queue_send_now(&self, id: &str, item_id: &str) -> anyhow::Result<()> {
        self.require(id)?.queue_send_now(item_id)
    }

    pub async fn retry_with_model(&self, id: &str, model: Option<String>) -> anyhow::Result<usize> {
        self.require(id)?.retry_with_model(model).await
    }

    /// Папка журналов сессий (`DATA_DIR/logs/sessions`).
    pub async fn take_unanswered(&self, id: &str) -> anyhow::Result<Option<UserInput>> {
        self.require(id)?.take_unanswered().await
    }

    pub fn logs_dir(&self) -> Option<&std::path::Path> {
        self.shared.logs_dir.as_deref()
    }

    pub fn close(&self, id: &str) {
        let Some(session) = self.sessions.lock().unwrap().remove(id) else { return };
        session.close();
        drop(session);
        self.bus(ManagerEvent::SessionsChanged);
        // Процесс claude отпускает сессию после выхода (до 3 с) — тогда и отдаём память системе.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                crate::mem::trim_heap();
            });
        }
    }

    pub fn close_all(&self) {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.close(&id);
        }
        // Остановка панели: накопленное время концов ходов — в файл.
        self.shared.store.flush();
    }

    /// Закрывает сессии без подписчиков, простаивающие дольше `max_idle` (кроме координаторов и работающих).
    /// Возвращает id закрытых.
    pub fn close_idle(&self, max_idle: Duration) -> Vec<String> {
        let now = Instant::now();
        let idle: Vec<String> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|s| {
                let st = s.state();
                s.listener_count() == 0
                    && now.duration_since(s.last_activity()) >= max_idle
                    && st.status != SessionStatus::Running
                    && !st.coordinator
            })
            .map(|s| s.id().to_string())
            .collect();
        for id in &idle {
            self.close(id);
        }
        idle
    }

    /// Фоновая проверка простоя: раз в 10 минут закрывает сессии, простоявшие 3 часа.
    pub fn spawn_idle_reaper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(IDLE_CHECK_EVERY);
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(manager) = weak.upgrade() else { break };
                manager.close_idle(IDLE_CLOSE_AFTER);
            }
        })
    }

    /// Фоновая запись времени концов ходов в `sessions.json` раз в [`STORE_FLUSH_EVERY`] (вне потоков tokio).
    pub fn spawn_store_flush(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(STORE_FLUSH_EVERY);
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(manager) = weak.upgrade() else { break };
                let shared = manager.shared.clone();
                drop(manager);
                let _ = tokio::task::spawn_blocking(move || shared.store.flush()).await;
            }
        })
    }

    /// История прошлой сессии из транскрипта Claude Code.
    pub async fn history(&self, sdk_session_id: &str, cwd: Option<&str>) -> Vec<ChatItem> {
        let dir = self.claude_config_dir.clone();
        let id = sdk_session_id.to_string();
        let cwd = cwd.map(str::to_string);
        let uploads = self.shared.uploads.clone();
        let cache = self.history_cache.clone();
        tokio::task::spawn_blocking(move || {
            let items = load_history_cached(&cache, &dir, &id, cwd.as_deref(), Some(&uploads));
            // Разобранный транскрипт (с base64 картинок) уже освобождён — вернуть его страницы.
            crate::mem::trim_heap();
            items
        })
            .await
            .context("чтение истории")
            .unwrap_or_default()
    }

    /// Убрать последнее сообщение владельца (и ответ на него) из транскрипта разговора
    /// (`crate::history::rewind_last_owner_message`). Процесс CLI держит разговор в памяти: сессию
    /// после этого перезапускают с `--resume`.
    pub async fn rewind_last_message(&self, sdk_session_id: &str, cwd: Option<&str>, expect: Option<&str>) -> anyhow::Result<ChatItem> {
        let dir = self.claude_config_dir.clone();
        let (id, cwd, expect) = (sdk_session_id.to_string(), cwd.map(str::to_string), expect.map(str::to_string));
        let uploads = self.shared.uploads.clone();
        tokio::task::spawn_blocking(move || {
            let path = crate::history::find_transcript(&dir, &id, cwd.as_deref()).context("нет транскрипта разговора")?;
            crate::history::rewind_last_owner_message(&path, Some(&uploads), expect.as_deref())
        })
        .await
        .context("откат сообщения")?
    }

    pub fn stored(&self, project: &str, task: Option<&str>) -> Vec<StoredSession> {
        self.shared.store.list(project, task)
    }

    pub fn find_stored(&self, sdk_session_id: &str) -> Option<StoredSession> {
        self.shared.store.find(sdk_session_id)
    }

    /// Все сохранённые сессии (менеджер чатов).
    pub fn all_stored(&self) -> Vec<StoredSession> {
        self.shared.store.all()
    }

    /// Убрать записи из sessions.json и вернуть их (для «Отменить»).
    pub fn take_stored(&self, ids: &[String]) -> Vec<StoredSession> {
        let taken = self.shared.store.take(ids);
        if !taken.is_empty() {
            self.bus(ManagerEvent::SessionsChanged);
        }
        taken
    }

    pub fn restore_stored(&self, entries: Vec<StoredSession>) {
        self.shared.store.restore(entries);
        self.bus(ManagerEvent::SessionsChanged);
    }

    pub fn stored_count(&self, project: &str, task: &str) -> usize {
        self.shared.store.count(project, task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_is_searched_again_only_when_the_saved_one_is_gone() {
        let saved = Path::new("/opt/claude");
        let found = PathBuf::from("/home/u/.local/bin/claude");
        // Есть — берём его, не ищем.
        assert_eq!(pick_claude(saved, |_| true, || panic!("не искать")), Some(saved.to_path_buf()));
        // Нет (поставили после старта, CLAUDE_PATH устарел) — ищем заново.
        assert_eq!(pick_claude(saved, |_| false, || Some(found.clone())), Some(found));
        // Нет нигде — ошибка с подсказкой у вызывающего.
        assert_eq!(pick_claude(Path::new("claude"), |_| false, || None), None);
    }
}
