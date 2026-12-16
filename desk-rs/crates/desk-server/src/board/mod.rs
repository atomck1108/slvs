//! Своя доска S.L.V.S. вместо agtx: задачи в `DATA_DIR/boards/<проект>.json`, агент задачи —
//! обычная сессия Claude Code панели в git worktree задачи, одна на все фазы (без `/clear`).
//! Куратор проекта — постоянная сессия-собеседник владельца; он и агенты работают с доской через
//! MCP-сервер, который отдаёт сам desk-server (`mcp.rs`, `POST /mcp/board`, токен на сессию).
//!
//! Единственная доска: прежнее `board.engine: "agtx"` не действует (задачи agtx один раз переносятся, `migrate.rs`).

pub mod engine;
pub mod actions;
pub mod autopilot;
pub mod brief;
pub mod chat_plan;
pub mod ci_watch;
pub mod code_graph;
pub mod code_graph_desk;
pub mod budget;
pub mod external;
pub mod digest;
pub mod efficiency;
pub mod context;
pub mod conventions;
pub mod gitops;
pub mod limits;
pub mod mcp;
pub mod mcp_out;
pub mod mcp_pick;
pub mod memory;
pub mod metrics;
pub mod migrate;
pub mod permit_decide;
pub mod permit_learn;
pub mod permit_library;
pub mod permits;
pub mod phase_model;
pub mod prices;
pub mod progress;
pub mod protected;
pub mod prompt_tier;
pub mod prompts;
pub mod pulse;
pub use pulse::PulseKind;
pub mod qa;
pub mod quality;
pub mod gate_resume;
pub mod decisions;
pub mod flaky;
pub mod routes;
pub mod rules_review;
pub mod schedule;
pub mod skill_inject;
pub mod skill_usage;
pub mod spend;
pub mod selfproj;
pub mod session;
pub mod store;
pub mod style;
pub mod tuning;
mod writer;
pub mod visual;
pub mod wake;
pub mod wake_subs;
pub mod warm;

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
pub(crate) mod memory_tests;
#[cfg(test)]
mod lang_tests;
#[cfg(test)]
mod effort_tests;
#[cfg(test)]
mod redmine_tests;
#[cfg(test)]
pub(crate) mod redmine_store_tests;
#[cfg(test)]
mod actions_tests;
#[cfg(test)]
mod wake_tests;
#[cfg(test)]
mod ci_watch_tests;
#[cfg(test)]
mod quality_tests;
#[cfg(test)]
mod robust_tests;
#[cfg(test)]
mod code_graph_tests;
#[cfg(test)]
mod selfproj_tests;
#[cfg(test)]
mod live_projects_tests;
#[cfg(test)]
mod chat_plan_tests;
#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod prompt_size_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod mr_links_tests;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{DeskConfig, GitPolicy, WorkProject};
pub use store::{BoardFile, Task};

/// `board` в конфиге.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardConfig {
    /// Сколько агентов доски проекта работают (ход идёт) одновременно.
    pub max_parallel: usize,
    /// Заметки панели будят куратора (сообщение между ходами); `false` — только заметка в ленте.
    pub wake_curator: bool,
    /// Агенты задач работают в своём worktree без вопросов (правила «в рамках проекта»).
    pub autonomy: bool,
    /// Сообщений между двумя агентами за 10 минут.
    pub peer_rate: usize,
    pub prompts: prompts::PhasePrompts,
    /// Короткие промпты фаз сильным моделям (`board.phasePromptsShort`, см. `prompt_tier.rs`).
    pub short_prompts: prompts::PhasePrompts,
    /// Префиксы id сильных моделей (`board.strongModels`, см. `prompt_tier.rs`).
    pub strong_models: Vec<String>,
    /// `--effort` куратора и агентов (`claude.effort` или `board.effort`, по умолчанию `high`).
    pub effort: String,
    /// Модель агентов, если ни задача, ни доска её не выбрали (по умолчанию `opus`).
    pub default_model: String,
    /// Прогрев worktree по проектам: папки из основного дерева и окружение агента.
    pub warmup: HashMap<String, Warmup>,
    /// Задачи сами идут planning → running → review → слияние → Done (`board.autoComplete`;
    /// `None` — да у проектов с git `merge`, у `ask` — никогда; проект перекрывает своим `autoComplete`).
    pub auto_complete: Option<bool>,
    /// Сколько раз отдавать агенту конфликт слияния, прежде чем встать (`board.autoMergeRetries`).
    pub auto_merge_retries: u32,
    /// Одно уведомление владельцу на готовую задачу (`board.notifyDone`).
    pub notify_done: bool,
    /// Неопасные запросы разрешения агентов задач у проектов с git `merge` сначала решает куратор
    /// (`board.curatorPermits`, по умолчанию да; см. `permits`).
    pub curator_permits: bool,
    /// Очевидную обычную работу в worktree задачи (сборка, тесты, чтение, правки) разрешает
    /// decision-модель, не дожидаясь куратора (`board.decidePermits`, по умолчанию да; см. `permit_decide`).
    pub decide_permits: bool,
    /// Сколько куратор думает над запросом, прежде чем он уйдёт владельцу (`board.curatorPermitMinutes`, 10).
    pub permit_timeout: Duration,
    /// План, записи и передача дел куратора и агентов (`board.memory`, см. `memory.rs`).
    pub memory: MemoryConfig,
    /// Активный режим куратора (`board.curator`, см. `autopilot.rs`).
    pub auto: autopilot::AutoConfig,
    /// Сжатие контекста (`board.context`, см. `context.rs`).
    pub context: context::ContextConfig,
    /// Пределы ресурсов агентов задач (`board.agentLimits`, см. `limits.rs`), как в конфиге.
    pub agent_limits: Value,
}

/// `board.memory`: `{ "enabled": true, "checkpointTurns": 3, "checkpointWaitSecs": 15, "summarizer": [] }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryConfig {
    pub enabled: bool,
    /// Снимок записей, если агент сам не обновлял план или записи столько ходов (0 — не делать).
    pub checkpoint_turns: u32,
    /// Перед плановым разрывом (переключение модели) ждать снимка не дольше стольких секунд.
    pub checkpoint_wait_secs: u64,
    /// Модели снимка по порядку; пусто — доступные из цепочки роли (`models.fallback`).
    pub summarizer: Vec<String>,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        MemoryConfig { enabled: true, checkpoint_turns: 3, checkpoint_wait_secs: 15, summarizer: vec![] }
    }
}

impl MemoryConfig {
    fn from_value(v: &Value) -> MemoryConfig {
        let d = MemoryConfig::default();
        MemoryConfig {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(d.enabled),
            checkpoint_turns: v.get("checkpointTurns").and_then(Value::as_u64).map(|n| n.min(1000) as u32).unwrap_or(d.checkpoint_turns),
            checkpoint_wait_secs: v.get("checkpointWaitSecs").and_then(Value::as_u64).map(|n| n.min(300)).unwrap_or(d.checkpoint_wait_secs),
            summarizer: v.get("summarizer").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default(),
        }
    }
}

/// `board.warmup.<проект>`: `{ "copy": [".godot"], "env": { "CARGO_TARGET_DIR": "~/…/target" } }`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Warmup {
    pub copy: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Default for BoardConfig {
    fn default() -> Self {
        BoardConfig {
            max_parallel: 3,
            wake_curator: true,
            autonomy: true,
            peer_rate: 6,
            prompts: prompts::PhasePrompts::default(),
            short_prompts: prompts::PhasePrompts::short(),
            strong_models: prompt_tier::DEFAULT_STRONG.iter().map(|s| s.to_string()).collect(),
            effort: "high".into(),
            default_model: "opus".into(),
            warmup: HashMap::new(),
            auto_complete: None,
            auto_merge_retries: 2,
            notify_done: true,
            curator_permits: true,
            decide_permits: true,
            permit_timeout: Duration::from_secs(600),
            memory: MemoryConfig::default(),
            auto: autopilot::AutoConfig::default(),
            context: context::ContextConfig::default(),
            agent_limits: Value::Null,
        }
    }
}

impl BoardConfig {
    /// `board` и `claude` из конфига; `home` — для `~` в путях прогрева.
    pub fn from_config(v: &Value, claude: &Value, home: &Path) -> BoardConfig {
        let d = BoardConfig::default();
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let phases = |key: &str, d: &prompts::PhasePrompts| {
            let p = &v[key];
            let ps = |k: &str, def: &str| p.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(def).to_string();
            prompts::PhasePrompts { planning: ps("planning", &d.planning), running: ps("running", &d.running), review: ps("review", &d.review), resume: ps("resume", &d.resume) }
        };
        BoardConfig {
            max_parallel: v.get("maxParallel").and_then(Value::as_u64).map(|n| n.clamp(1, 32) as usize).unwrap_or(d.max_parallel),
            wake_curator: v.get("wakeCurator").and_then(Value::as_bool).unwrap_or(d.wake_curator),
            autonomy: v.get("autonomy").and_then(Value::as_bool).unwrap_or(d.autonomy),
            peer_rate: v.get("peerRate").and_then(Value::as_u64).map(|n| n.clamp(1, 1000) as usize).unwrap_or(d.peer_rate),
            prompts: phases("phasePrompts", &d.prompts),
            short_prompts: phases("phasePromptsShort", &d.short_prompts),
            strong_models: prompt_tier::parse_strong(&v["strongModels"]),
            effort: s("effort").or_else(|| claude.get("effort").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)).unwrap_or(d.effort),
            default_model: s("defaultModel").unwrap_or(d.default_model),
            warmup: v
                .get("warmup")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .map(|(pid, w)| {
                            let copy = w.get("copy").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
                            let env = w
                                .get("env")
                                .and_then(Value::as_object)
                                .map(|e| e.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), crate::config::resolve_path(v, home)))).collect())
                                .unwrap_or_default();
                            (pid.clone(), Warmup { copy, env })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            auto_complete: v.get("autoComplete").and_then(Value::as_bool),
            auto_merge_retries: v.get("autoMergeRetries").and_then(Value::as_u64).map(|n| n.min(10) as u32).unwrap_or(d.auto_merge_retries),
            notify_done: v.get("notifyDone").and_then(Value::as_bool).unwrap_or(d.notify_done),
            curator_permits: v.get("curatorPermits").and_then(Value::as_bool).unwrap_or(d.curator_permits),
            decide_permits: v.get("decidePermits").and_then(Value::as_bool).unwrap_or(d.decide_permits),
            permit_timeout: v
                .get("curatorPermitMinutes")
                .and_then(Value::as_f64)
                .filter(|m| m.is_finite() && *m >= 0.0)
                .map(|m| Duration::from_secs_f64((m * 60.0).min(24.0 * 3600.0)))
                .unwrap_or(d.permit_timeout),
            memory: MemoryConfig::from_value(&v["memory"]),
            auto: autopilot::AutoConfig::from_value(&v["curator"]),
            context: context::ContextConfig::from_value(&v["context"]),
            agent_limits: v["agentLimits"].clone(),
        }
    }
}

/// Проект доски: репозитории проекта (у главного — репозитории `redmineBoard.agtx`/`projectHints`) и его настройки.
#[derive(Debug, Clone)]
pub struct ProjectCtx {
    pub id: String,
    pub name: String,
    /// (имя, папка) git-репозиториев, в которых могут жить задачи.
    pub repos: Vec<(String, String)>,
    pub git: GitPolicy,
    pub autonomy: bool,
    /// Папки проекта: рабочая и дополнительные.
    pub dirs: Vec<String>,
    /// Проект в виде `WorkProject` (маршрутизатор, промпт).
    pub work: WorkProject,
}

impl ProjectCtx {
    pub fn default_repo(&self) -> Option<&(String, String)> {
        self.repos.first()
    }
    pub fn repo(&self, name_or_path: &str) -> Option<&(String, String)> {
        self.repos.iter().find(|(n, p)| n == name_or_path || p == name_or_path)
    }
    /// Удалённый GitHub/GitLab репозитория из настроек проекта (по папке).
    pub fn remote(&self, path: &str) -> Option<&crate::config::RepoRemote> {
        self.work.repo_list.iter().find(|r| r.path == path).and_then(|r| r.remote.as_ref())
    }
}

fn is_git(path: &str) -> bool {
    Path::new(path).join(".git").exists()
}

pub(crate) fn dir_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// Проект доски по id; `None` — у проекта нет git-репозитория (доски нет).
pub fn project_ctx(config: &DeskConfig, pid: &str) -> Option<ProjectCtx> {
    let p = config.project(pid)?;
    let mut paths: Vec<String> = Vec::new();
    for r in p.agtx.iter().chain(p.repos.iter()).chain(std::iter::once(&p.claude.cwd)) {
        if is_git(r) && !paths.contains(r) {
            paths.push(r.clone());
        }
    }
    if paths.is_empty() {
        return None;
    }
    let mut dirs = vec![p.claude.cwd.clone()];
    dirs.extend(p.claude.additional_directories.iter().cloned());
    for r in &paths {
        if !dirs.contains(r) {
            dirs.push(r.clone());
        }
    }
    Some(ProjectCtx {
        id: p.id.clone(),
        name: p.name.clone(),
        repos: paths
            .iter()
            .map(|r| (p.repo_list.iter().find(|x| &x.path == r).map_or_else(|| dir_name(r), |x| x.name.clone()), r.clone()))
            .collect(),
        git: p.git,
        autonomy: p.autonomy,
        dirs,
        work: p.clone(),
    })
}

/// Ответ куратора агенту, ждущему в `ask_curator`: текст и картинки (блоками image в результате вызова).
pub type CuratorAnswer = (String, Vec<crate::claude_api::InlineImage>);

/// Кто вызывает MCP доски.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    Curator,
    Task(String),
    /// Обычный чат проекта (без доски): только `show_image` и `share_file` (`shared_files.rs`).
    Chat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub project: String,
    pub role: Role,
    /// Обычный чат: ключ его плана (`chat_plan.rs`) — номер Redmine, ключ задачи проекта или
    /// `general`; `None` — токен проекта без плана (или не чат).
    pub chat: Option<String>,
}

/// Состояние своей доски в памяти: кэш файлов, токены MCP, наблюдатели сессий, ожидания ответов.
pub struct Board {
    data_dir: PathBuf,
    boards: Mutex<HashMap<String, Arc<BoardFile>>>,
    /// Запись досок на диск в своём потоке (`writer.rs`).
    writer: writer::Writer,
    tokens: Mutex<HashMap<String, Caller>>,
    /// Наблюдатели сессий задач: id сессии панели → задача.
    watchers: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    /// Прогресс по ленте сессии: (проект, задача) → разбор.
    tracks: Mutex<HashMap<(String, String), progress::Track>>,
    /// `ask_curator` с ожиданием: (проект, задача) → кому отдать ответ куратора.
    asks: Mutex<HashMap<(String, String), tokio::sync::oneshot::Sender<CuratorAnswer>>>,
    /// Запросы разрешения агентов у куратора: id карточки → запрос (`permits`).
    pub permits: Mutex<HashMap<String, permits::Pending>>,
    /// Сообщения между агентами: (проект, от, кому) → время отправок.
    rate: Mutex<HashMap<(String, String, String), VecDeque<Instant>>>,
    /// Замки проектов: запуск сессий и переходы — по одному.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Взятые сейчас замки: номер → (ключ, где взят, с какого момента) — для журнала и `/api/diag/board-locks`.
    held: HeldLocks,
    held_seq: std::sync::atomic::AtomicU64,
    /// `http://127.0.0.1:<порт>` сервера: адрес MCP для сессий.
    base_url: OnceLock<String>,
    /// Шина событий панели: пульс задач (`pulse.rs`). Нет — пульс не шлётся.
    bus: OnceLock<crate::util::Bus>,
    /// План, записи и передача дел куратора и агентов (`memory.rs`).
    pub memory: memory::MemoryStore,
    /// Метрики задач и куратора (`metrics/`).
    pub metrics: metrics::Metrics,
    /// Вопросы владельцу, собранные в карточки «Нужны решения» (`decisions.rs`).
    pub decisions: decisions::Decisions,
}

impl Board {
    pub fn new(data_dir: &Path) -> Arc<Board> {
        Arc::new(Board {
            data_dir: data_dir.to_path_buf(),
            boards: Mutex::new(HashMap::new()),
            writer: writer::Writer::new(data_dir),
            tokens: Mutex::new(HashMap::new()),
            watchers: Mutex::new(HashMap::new()),
            tracks: Mutex::new(HashMap::new()),
            asks: Mutex::new(HashMap::new()),
            permits: Mutex::new(HashMap::new()),
            rate: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            held: Arc::new(Mutex::new(HashMap::new())),
            held_seq: std::sync::atomic::AtomicU64::new(0),
            base_url: OnceLock::new(),
            bus: OnceLock::new(),
            memory: memory::MemoryStore::new(&data_dir.join("projects")),
            metrics: metrics::Metrics::new(data_dir),
            decisions: decisions::Decisions::default(),
        })
    }

    pub fn set_bus(&self, bus: crate::util::Bus) {
        let _ = self.bus.set(bus);
    }

    pub fn set_port(&self, port: u16) {
        let _ = self.base_url.set(format!("http://127.0.0.1:{port}"));
    }

    pub fn base_url(&self, config: &DeskConfig) -> String {
        self.base_url.get().cloned().unwrap_or_else(|| format!("http://127.0.0.1:{}", config.port))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Кэш досок. Отравленный паникой замок не валит доску навсегда: доска в нём заменяется
    /// целиком (`Arc`), недоделанной быть не может.
    fn boards(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<BoardFile>>> {
        self.boards.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Доска проекта из кэша (первый раз — с диска; перенос старых данных уходит в запись).
    fn loaded<'a>(&self, boards: &'a mut HashMap<String, Arc<BoardFile>>, pid: &str) -> &'a mut Arc<BoardFile> {
        boards.entry(pid.to_string()).or_insert_with(|| {
            let (board, migrated) = store::read(&self.data_dir, pid);
            let board = Arc::new(board);
            if migrated {
                self.writer.submit(pid, board.clone());
            }
            board
        })
    }

    /// Снимок доски проекта: общий `Arc`, без копии; изменения доски его не трогают.
    pub fn get(&self, pid: &str) -> Arc<BoardFile> {
        self.loaded(&mut self.boards(), pid).clone()
    }

    /// Прочитать снимок доски (вне замка досок).
    pub fn with<R>(&self, pid: &str, f: impl FnOnce(&BoardFile) -> R) -> R {
        f(&self.get(pid))
    }

    /// Изменить доску и сохранить; результат замыкания — наружу.
    #[track_caller]
    pub fn update<R>(&self, pid: &str, f: impl FnOnce(&mut BoardFile) -> R) -> anyhow::Result<R> {
        self.update_at(pid, std::panic::Location::caller(), |board| {
            let mut next = board.clone();
            let r = f(&mut next);
            Ok((r, Some(next)))
        })
    }

    /// Доска проекта есть: файл на диске или запись в очереди писателя.
    pub fn stored(&self, pid: &str) -> bool {
        self.writer.pending(pid) || store::file_path(&self.data_dir, pid).exists()
    }

    /// Дождаться записи всех досок на диск (остановка сервера, тесты); `false` — не успели.
    pub fn flush(&self, timeout: Duration) -> bool {
        self.writer.flush(timeout)
    }

    /// Общая часть записи: `f` по доске под замком даёт результат и новую доску (`None` — без
    /// изменений). Новая доска, отличная от прежней, становится текущей и под тем же замком
    /// уходит в очередь записи (порядок версий сохраняется); сериализация, диск и метрики —
    /// после замка.
    fn update_at<R>(&self, pid: &str, at: &std::panic::Location<'_>, f: impl FnOnce(&BoardFile) -> anyhow::Result<(R, Option<BoardFile>)>) -> anyhow::Result<R> {
        let started = Instant::now();
        let mut boards = self.boards();
        let board = self.loaded(&mut boards, pid);
        let (r, next) = f(board)?;
        let mut changed = None;
        if let Some(next) = next.filter(|n| n != &**board) {
            let next = Arc::new(next);
            let old = std::mem::replace(board, next.clone());
            self.writer.submit(pid, next.clone());
            changed = Some((old, next));
        }
        drop(boards);
        if let Some((old, new)) = changed {
            self.metrics.observe(pid, metrics::Observed::of(&old, &new));
        }
        let took = started.elapsed();
        if took > SLOW_LOCK {
            tracing::warn!("доска {pid}: запись держала замок {} мс ({at})", took.as_millis());
        }
        Ok(r)
    }

    /// Изменить задачу; задачи нет — ошибка. Замыкание правит копию одной задачи: ничего не
    /// изменило — доска не копируется и не пишется, `updatedAt` прежний; изменило — `updatedAt`
    /// новый и доска сохраняется.
    #[track_caller]
    pub fn update_task<R>(&self, pid: &str, id: &str, f: impl FnOnce(&mut Task) -> R) -> anyhow::Result<R> {
        let (r, pulse) = self.update_at(pid, std::panic::Location::caller(), |b| {
            let i = b.tasks.iter().position(|t| t.id == id).ok_or_else(|| anyhow::anyhow!("Задачи {id} нет на доске"))?;
            let cur = &b.tasks[i];
            let mut t = cur.clone();
            let r = f(&mut t);
            if t == *cur {
                return Ok(((r, None), None));
            }
            t.updated_at = store::now();
            let pulse = pulse::pulse_kind(&pulse::snap(cur), &pulse::snap(&t)).map(|kind| (t.number, t.title.clone(), kind));
            let mut next = b.clone();
            next.tasks[i] = t;
            Ok(((r, pulse), Some(next)))
        })?;
        if let (Some((number, title, kind)), Some(bus)) = (pulse, self.bus.get()) {
            bus.emit(crate::types::DeskEvent::BoardPulse { project: pid.to_string(), task: id.to_string(), number, title, kind });
        }
        Ok(r)
    }

    pub fn task(&self, pid: &str, id: &str) -> anyhow::Result<Task> {
        self.with(pid, |b| b.task(id).cloned()).ok_or_else(|| anyhow::anyhow!("Задачи {id} нет на доске"))
    }

    /// Строка истории задачи.
    pub fn log(&self, pid: &str, id: &str, kind: &str, text: &str) {
        let _ = self.update_task(pid, id, |t| {
            t.history.push(store::HistoryEntry { at: store::now(), kind: kind.into(), text: store::clip(text, 2000) });
            let n = t.history.len();
            if n > 300 {
                t.history.drain(..n - 300);
            }
        });
    }

    pub fn lock(&self, pid: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks.lock().unwrap_or_else(|e| e.into_inner()).entry(pid.to_string()).or_default().clone()
    }

    /// Взять замок `key` (проект, `<проект>#curator`, `<проект>#task#<id>`): долгое ожидание и
    /// долгое удержание (> 500 мс) пишутся в журнал с местом вызова; взятые видны в
    /// `GET /api/diag/board-locks`.
    #[track_caller]
    pub fn lock_for(&self, key: &str) -> impl std::future::Future<Output = LockGuard> + Send + 'static {
        let at = std::panic::Location::caller();
        let lock = self.lock(key);
        let held = self.held.clone();
        let n = self.held_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = key.to_string();
        async move {
            let started = Instant::now();
            let guard = lock.lock_owned().await;
            let waited = started.elapsed();
            if waited > SLOW_LOCK {
                tracing::warn!("доска: замок {key} ждали {} мс ({at})", waited.as_millis());
            }
            held.lock().unwrap_or_else(|e| e.into_inner()).insert(n, (key.clone(), at, Instant::now()));
            LockGuard { _guard: guard, held, n, key, at, since: Instant::now() }
        }
    }

    /// Взятые сейчас замки доски: ключ, место, сколько держатся.
    pub fn held_locks(&self) -> Vec<Value> {
        let mut v: Vec<(String, String, u128)> = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|(k, at, since)| (k.clone(), at.to_string(), since.elapsed().as_millis()))
            .collect();
        v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        v.into_iter().map(|(key, at, ms)| serde_json::json!({ "key": key, "at": at, "heldMs": ms })).collect()
    }

    /// Новый токен MCP для сессии.
    pub fn issue_token(&self, caller: Caller) -> String {
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let mut tokens = self.tokens.lock().unwrap();
        // У сессии один живой токен: прежние того же вызывающего снимаются.
        tokens.retain(|_, c| *c != caller);
        tokens.insert(token.clone(), caller);
        token
    }

    /// Токен MCP `slvs` для обычных чатов проекта: один на проект, живёт до перезапуска панели
    /// (не перевыпускается — иначе новый чат отключил бы прежние).
    pub fn chat_token(&self, pid: &str) -> String {
        let caller = Caller { project: pid.to_string(), role: Role::Chat, chat: None };
        let mut tokens = self.tokens.lock().unwrap();
        if let Some((t, _)) = tokens.iter().find(|(_, c)| **c == caller) {
            return t.clone();
        }
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        tokens.insert(token.clone(), caller);
        token
    }

    /// Файл `--mcp-config` сервера `slvs` для обычных чатов проекта.
    pub fn chat_mcp_config(&self, config: &DeskConfig, pid: &str) -> anyhow::Result<String> {
        let token = self.chat_token(pid);
        self.write_mcp_config(config, &format!("{}-chat", crate::uploads::safe_segment(pid)), &token)
    }

    /// Токен и файл `--mcp-config` обычного чата с планом (`chat_plan.rs`): один на проект и
    /// ключ чата — новая сессия той же задачи попадает в тот же план.
    pub fn chat_plan_mcp_config(&self, config: &DeskConfig, pid: &str, key: &str) -> anyhow::Result<String> {
        let caller = Caller { project: pid.to_string(), role: Role::Chat, chat: Some(key.to_string()) };
        let token = {
            let mut tokens = self.tokens.lock().unwrap();
            match tokens.iter().find(|(_, c)| **c == caller) {
                Some((t, _)) => t.clone(),
                None => {
                    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
                    tokens.insert(token.clone(), caller);
                    token
                }
            }
        };
        self.write_mcp_config(config, &format!("{}-chat-{}", crate::uploads::safe_segment(pid), crate::uploads::safe_segment(key)), &token)
    }

    pub fn caller(&self, token: &str) -> Option<Caller> {
        self.tokens.lock().unwrap().get(token).cloned()
    }

    /// Файл `--mcp-config` с сервером `slvs` для сессии.
    pub fn write_mcp_config(&self, config: &DeskConfig, name: &str, token: &str) -> anyhow::Result<String> {
        let dir = self.data_dir.join("board-mcp");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{name}.json"));
        let body = serde_json::json!({
            "mcpServers": { "slvs": { "type": "http", "url": format!("{}/mcp/board", self.base_url(config)), "headers": { "Authorization": format!("Bearer {token}") } } }
        });
        crate::util::write_atomic_private(&path, body.to_string())?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Папка проектных знаний: инструкции и файлы проекта.
    pub fn knowledge_dir(&self, pid: &str) -> PathBuf {
        let safe: String = pid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        self.data_dir.join("projects").join(safe)
    }

    pub fn instructions(&self, pid: &str) -> String {
        INSTRUCTIONS.get(&self.knowledge_dir(pid).join("instructions.md"), |p| std::fs::read_to_string(p).unwrap_or_default().trim().to_string())
    }

    pub fn set_instructions(&self, pid: &str, text: &str) -> anyhow::Result<()> {
        let path = self.knowledge_dir(pid).join("instructions.md");
        let res = crate::util::write_atomic(&path, text.trim());
        INSTRUCTIONS.invalidate(&path);
        res?;
        Ok(())
    }

    pub fn files_dir(&self, pid: &str) -> PathBuf {
        self.knowledge_dir(pid).join("files")
    }
}

/// Инструкции проектов (`instructions.md`); перечитываются, когда файл поменялся.
static INSTRUCTIONS: crate::util::FileCache<String> = crate::util::FileCache::new();

/// Взятые замки: номер → (ключ, место взятия, с какого момента).
type HeldLocks = Arc<Mutex<HashMap<u64, (String, &'static std::panic::Location<'static>, Instant)>>>;

/// С какого времени удержание и ожидание замка доски — в журнал.
pub const SLOW_LOCK: std::time::Duration = std::time::Duration::from_millis(500);

/// Взятый замок доски: при отпускании — запись, если держали долго.
pub struct LockGuard {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    held: HeldLocks,
    n: u64,
    key: String,
    at: &'static std::panic::Location<'static>,
    since: Instant,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.n);
        let took = self.since.elapsed();
        if took > SLOW_LOCK {
            tracing::warn!("доска: замок {} держали {} мс ({})", self.key, took.as_millis(), self.at);
        }
    }
}

/// Своя доска включена и у проекта она есть.
/// Почему у проекта нет доски — владельцу и куратору (а не молча пропавшая задача).
pub fn no_board_reason(config: &DeskConfig, pid: &str) -> String {
    match config.project(pid) {
        None => format!("Нет проекта «{pid}»"),
        Some(p) if p.repos.is_empty() && p.repos_root.is_some() => format!(
            "У проекта {} нет репозиториев и доски: в папке репозиториев {} нет git-репозиториев (ищутся папки первого уровня с .git, кроме ignoreRepos) — положите туда репозиторий или укажите «Репозитории» в настройках проекта",
            p.name,
            p.repos_root.as_deref().unwrap_or_default()
        ),
        Some(p) if p.repos.is_empty() => {
            format!("У проекта {} нет репозиториев — добавьте их в настройках проекта (Настройки → {} → Репозитории): без git-репозитория доски нет", p.name, p.name)
        }
        Some(p) => format!(
            "У проекта {} нет доски: ни одна папка из «Репозиториев» не git-репозиторий ({}) — проверьте пути в настройках проекта",
            p.name,
            p.repos.join(", ")
        ),
    }
}

/// У проекта есть своя доска (хотя бы один git-репозиторий).
/// Ответ маршрутов доски для проекта без своей доски — на языке панели.
pub fn no_board(config: &DeskConfig) -> crate::app::ApiError {
    crate::app::ApiError::new(404, config.lang.tr("У проекта нет своей доски", "The project has no board of its own"))
}

pub fn native(config: &DeskConfig, pid: &str) -> bool {
    project_ctx(config, pid).is_some()
}

/// Переходы задачи (`POST …/board/tasks/:id/move`), названия — как были у agtx.
pub const MOVE_ACTIONS: [&str; 9] = [
    "research",
    "move_to_planning",
    "move_to_running",
    "move_forward",
    "move_to_review",
    "move_to_done",
    "move_to_done_and_merge",
    "resume",
    "escalate_to_user",
];
