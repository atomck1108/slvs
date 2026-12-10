//! Типы API — зеркало `workspaCE/shared/types.ts` (кроме Claude, они в [`crate::claude_api`]).
//! JSON совпадает с TS: camelCase, `null` для отсутствующих значений.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Этап задачи по статусу Redmine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    New,
    Dev,
    Review,
    Test,
    Deploy,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Done,
    Partial,
    Todo,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadinessStep {
    pub key: String,
    pub label: String,
    pub state: StepState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Readiness {
    pub steps: Vec<ReadinessStep>,
    pub percent: u32,
    pub next: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueStatus {
    pub id: i64,
    pub name: String,
    pub is_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedmineIssue {
    pub id: i64,
    pub url: String,
    pub subject: String,
    pub tracker: String,
    pub status: IssueStatus,
    pub stage: Stage,
    pub priority: String,
    pub project: String,
    pub author: String,
    pub assigned_to: Option<String>,
    pub vectors: Vec<String>,
    pub created_on: String,
    pub updated_on: String,
    /// Поля задачи Redmine сборки владельца ([`crate::ext::IssueExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::IssueExt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    pub id: i64,
    pub user: String,
    pub created_on: String,
    pub notes: String,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: i64,
    pub filename: String,
    pub size: i64,
    pub content_type: String,
    pub author: String,
    pub created_on: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedmineIssueDetail {
    #[serde(flatten)]
    pub issue: RedmineIssue,
    pub description: String,
    pub journals: Vec<Journal>,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskNote {
    pub rel_path: String,
    pub abs_path: String,
    pub title: String,
    pub task_id: Option<i64>,
    pub issue: Option<i64>,
    pub agtx_id: Option<String>,
    /// Задача своей доски (`board: <id>` во frontmatter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_id: Option<String>,
    pub bug: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub projects: Vec<String>,
    pub branches: Vec<String>,
    pub updated: Option<String>,
    pub obsidian_url: String,
    pub mr_links: Vec<String>,
    pub open_questions: Vec<String>,
    pub warnings: Vec<String>,
    pub has_analysis: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskNoteDetail {
    #[serde(flatten)]
    pub note: TaskNote,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitInfo {
    pub hash: String,
    pub subject: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchState {
    pub repo: String,
    pub branch: String,
    pub base: String,
    pub is_current: bool,
    pub ahead: i64,
    pub behind: i64,
    pub dirty: i64,
    pub on_remote: bool,
    pub unpushed: Option<i64>,
    pub merged: bool,
    pub last_commit: Option<CommitInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectSource {
    Note,
    Branch,
    Guess,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskProject {
    pub name: String,
    pub source: ProjectSource,
    pub known: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: i64,
    pub title: String,
    pub stage: Stage,
    pub redmine: Option<RedmineIssue>,
    pub note: Option<TaskNote>,
    pub projects: Vec<TaskProject>,
    pub branches: Vec<BranchState>,
    pub readiness: Readiness,
    pub sessions: usize,
    /// Когда агент (чат Claude по задаче) последний раз что-то делал — для сортировки «Что дальше».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_agent_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDetail {
    #[serde(flatten)]
    pub summary: TaskSummary,
    pub redmine_detail: Option<RedmineIssueDetail>,
    pub note_body: Option<String>,
    pub commits: BTreeMap<String, Vec<CommitInfo>>,
    pub dirty_files: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMeta {
    pub rel_path: String,
    pub obsidian_url: String,
    pub kind: Option<String>,
    pub stack: Vec<String>,
    pub pm: Option<String>,
    pub depends_on: Vec<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    pub name: String,
    pub path: String,
    pub remote_url: Option<String>,
    pub web_url: Option<String>,
    pub base: Option<String>,
    pub current_branch: Option<String>,
    pub dirty: i64,
    pub ahead: i64,
    pub behind: i64,
    pub has_upstream: bool,
    pub last_commit: Option<CommitInfo>,
    pub last_fetch: Option<String>,
    pub meta: Option<ProjectMeta>,
    pub task_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessStatus {
    pub ok: bool,
    pub message: String,
    pub path: Option<String>,
    pub active: bool,
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub lessons: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedmineSourceStatus {
    pub ok: bool,
    pub message: String,
    pub user: Option<String>,
    pub url: String,
    /// Не подключено (не настроено): не ошибка — в панели серым, без красного.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsidianSourceStatus {
    pub ok: bool,
    pub message: String,
    pub vault: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitSourceStatus {
    pub ok: bool,
    pub message: String,
    pub root: String,
    pub repos: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSourceStatus {
    pub ok: bool,
    pub message: String,
    pub executable: String,
    pub cwd: String,
    pub additional_directories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppStatus {
    pub redmine: RedmineSourceStatus,
    pub obsidian: ObsidianSourceStatus,
    pub git: GitSourceStatus,
    pub claude: ClaudeSourceStatus,
    pub harness: HarnessStatus,
    /// Bothub настроен ([`crate::projects::bothub_configured`]): иначе веб его не показывает.
    pub bothub: bool,
    /// Версия сборки ([`crate::VERSION`]).
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanDoc {
    pub rel_path: String,
    pub obsidian_url: String,
    pub updated: Option<String>,
    pub body: String,
}

// ---------- события панели ----------

/// Откуда пришло `tasks-changed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeSource {
    Vault,
    Git,
    Claude,
    Redmine,
    Board,
}

/// `DeskEvent` — то, что уходит в `/api/events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum DeskEvent {
    /// Проекты поменялись в настройках (добавлен, правка, удалён, порядок): списки проектов — заново.
    ProjectsChanged,
    /// Сменился язык интерфейса (`ui.lang`, `i18n.rs`): панель, трей и меню переводятся без перезапуска.
    LangChanged { lang: crate::i18n::Lang },
    TasksChanged {
        source: ChangeSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    SessionsChanged,
    BoardChanged { project: String, connected: bool },
    /// Записан запрос к BotHub (`bothub_usage.rs`); `session` — сессия панели, если известна.
    BothubUsage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Записан ход модели Cursor (`cursor_usage.rs`).
    CursorUsage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Провайдер исчерпан или снова работает (`provider_health.rs`): обновить модели и «Лимиты».
    ProviderHealth,
    /// CLIProxy (пере)запущен или сменил провайдеров: кэш моделей уже перечитан — фронт обновляет
    /// списки моделей без перезагрузки страницы (`models::refresh`).
    ModelsChanged,
    /// Изменилось состояние обновления S.L.V.S. (`update.rs`); `manual` — проверка по запросу.
    UpdateChanged { manual: bool },
    /// Новый запрос разрешения в «Ждут решения» (`approvals/`).
    ApprovalNew { approval: Box<crate::approvals::Approval> },
    /// Запрос решён (кем — `by`) или истёк.
    #[serde(rename_all = "camelCase")]
    ApprovalResolved {
        id: String,
        session_id: String,
        state: crate::approvals::ApprovalState,
        by: Option<String>,
        at: Option<String>,
    },
    /// Остановка Claude на пороге лимита изменилась (`claude_stop/`); `notice` — показать уведомление.
    ClaudeStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice: Option<crate::claude_stop::StopNotice>,
    },
    /// Модель сессии переключена автоматически или вернулась (`failover.rs`); `notice` — уведомление
    /// на пачку переключений.
    ModelFailover {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice: Option<crate::claude_stop::StopNotice>,
    },
    /// MCP или скиллы проекта изменились, или карточка ждёт владельца (`project_mcp/`).
    McpChanged { project: String },
    /// Место на диске: чистка прошла или свободного места стало меньше порога / снова хватает (`disk.rs`).
    DiskChanged { low: bool },
    /// У проекта новая сессия куратора (подъём закрытого, перезапуск, новая часть разговора):
    /// чат куратора в панели переходит на неё сам (`board/session/`). `previous` — прежняя сессия.
    #[serde(rename_all = "camelCase")]
    CuratorSession {
        project: String,
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<String>,
    },
    /// Задача доски сменила состояние, заметное владельцу (`board::pulse_kind`): агент взялся за
    /// работу, закончил ход, упал или встал, задача в Done.
    BoardPulse { project: String, task: String, number: u64, title: String, kind: crate::board::PulseKind },
    /// События сборки (`ext::ExtEvent`, со своим `type`).
    #[serde(untagged)]
    Ext(crate::ext::ExtEvent),
}

/// Файл или картинка, приложенные к сообщению Claude (тот же тип, что у сессий `desk_claude`).
pub use desk_claude::ChatAttachment;

/// Push-уведомление (`push.ts::PushMessage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushMessage {
    pub title: String,
    pub body: String,
    /// Адрес внутри панели: «#/p/mygame/board/<id>».
    pub url: String,
    /// Одинаковый tag заменяет прошлое уведомление на телефоне.
    pub tag: String,
}

// ---------- проекты ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectKind {
    /// Проект с Redmine: задачи Redmine, доска по номерам задач.
    Redmine,
    Work,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectFeatures {
    pub redmine: bool,
    pub github: Option<String>,
    /// Вкладка доски: своя доска есть или у проекта с Redmine — причина, почему её нет.
    pub board: bool,
    pub bugs: Option<String>,
    pub notes: Option<String>,
    pub repos: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub kind: ProjectKind,
    pub claude_cwd: String,
    pub features: ProjectFeatures,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSourceStatus {
    pub key: String,
    pub label: String,
    pub ok: bool,
    pub message: String,
    /// Не подключено (не настроено): не ошибка — в панели серым, без красного.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectStatus {
    pub id: String,
    pub sources: Vec<ProjectSourceStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubIssue {
    pub number: i64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub labels: Vec<String>,
    pub updated_at: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubPr {
    pub number: i64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub branch: String,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub closes: Vec<i64>,
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgtxTask {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub agent: Option<String>,
    pub phase_status: Option<String>,
    pub phase_age_secs: Option<f64>,
    pub agent_state: Option<String>,
    pub blocked_reason: Option<String>,
    pub branch: Option<String>,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
    pub worktree_path: Option<String>,
    pub deps_satisfied: bool,
    pub referenced_tasks: Vec<String>,
    pub escalation: Option<String>,
    pub updated_at: Option<String>,
    /// Модель следующего запуска агента (`task_models.rs`); `None` — Claude Code по умолчанию.
    #[serde(default)]
    pub model: Option<String>,
    /// Откуда модель: `task`, `project`, `router`, `fallback` (остановка Claude).
    #[serde(default)]
    pub model_source: Option<String>,
    /// Своя модель задачи (`auto`, `default` или id).
    #[serde(default)]
    pub model_override: Option<String>,
    /// Что выбрано для задачи с учётом доски: `auto`, `default`, id; `None` — по умолчанию.
    #[serde(default)]
    pub model_choice: Option<String>,
    /// Решение маршрутизатора.
    #[serde(default)]
    pub route: Option<crate::model_router::Decision>,
    /// С какой моделью обёртка запустила агента последний раз (`""` — по умолчанию).
    #[serde(default)]
    pub launched_model: Option<String>,
    /// Агент переключён на запасную модель (`failover.rs`): причина для карточки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_reason: Option<String>,
    /// Свой уровень рассуждения задачи (`low`…`max`); нет — уровень доски.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Как уровень лёг на модель при последнем запуске: «--effort=high», «вариант модели …», «не применяется к …».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_note: Option<String>,
    /// Пауза: нет модели не слабее своей — причина для карточки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_pause: Option<String>,
}

/// Модели доски (`task_models.rs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardModels {
    pub default_model: Option<String>,
    pub fallback_model: Option<String>,
    /// `limits.claude.agtxFallbackModel`.
    pub global_fallback_model: Option<String>,
    pub claude_stopped: bool,
    /// Модель агентов доски без своей модели и без решения маршрутизатора.
    pub effective_default: Option<String>,
    /// Маршрутизатор включён (`router.enabled`).
    pub router_on: bool,
    /// Уровень рассуждения доски (`board.effort`) — у задач без своего.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardState {
    pub registered: bool,
    pub connected: bool,
    pub tasks: Vec<AgtxTask>,
    pub error: Option<String>,
    /// Модели агентов доски (только в ответе `/board`).
    #[serde(default)]
    pub models: Option<BoardModels>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BugEntry {
    pub number: i64,
    pub date: String,
    pub title: String,
    #[serde(rename = "where")]
    pub where_: String,
    pub found_by: String,
    pub status: String,
    pub commit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkSource {
    Agtx,
    /// Задача своей доски (`board.engine: native`).
    Board,
    Pr,
    Issue,
    Bug,
    Note,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkTask {
    pub key: String,
    pub project_id: String,
    pub source: WorkSource,
    pub title: String,
    pub stage: Stage,
    pub status_label: String,
    pub updated: Option<String>,
    pub url: Option<String>,
    pub issue: Option<GithubIssue>,
    pub pr: Option<GithubPr>,
    pub agtx: Option<AgtxTask>,
    pub bug: Option<BugEntry>,
    pub note: Option<TaskNote>,
    pub branches: Vec<BranchState>,
    pub readiness: Readiness,
    pub sessions: usize,
    /// Задача своей доски: номер, заморозка и прогресс — те же, что на доске.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<BoardMark>,
}

/// Задача своей доски на странице задач и в подробностях: всё — из той же доски, той же функции
/// прогресса (`board::engine::progress`) и локальной копии git/GitHub, что и карточка доски.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BoardMark {
    pub id: String,
    pub number: u64,
    /// Колонка доски: backlog | planning | running | review | done.
    pub status: String,
    /// Фаза агента: queued | working | ready | blocked | exited | idle.
    pub phase: Option<String>,
    pub frozen: bool,
    /// Делает куратор сам (`take_task`).
    pub curator: bool,
    pub priority: String,
    /// Прогресс доски (`board::engine::progress`): процент и «примерно».
    pub percent: u8,
    pub approximate: bool,
    /// Откуда процент: todos | plan | phase | git.
    pub progress_source: String,
    /// Номер задачи в agtx, если пришла оттуда (вторичная отметка).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agtx_id: Option<String>,
    /// Почему стоит (заморожена, ждёт зависимостей, агент остановлен…).
    pub dormant: Option<String>,
    pub pending_phase: Option<String>,
    pub blocked_reason: Option<String>,
    pub description: String,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    pub worktree: Option<String>,
    /// Живая сессия агента (панель) и есть ли разговор, который можно продолжить («Чат»).
    pub session_id: Option<String>,
    pub has_session: bool,
    pub last_report: Option<String>,
    pub pr_number: Option<i64>,
    /// `merge` | `ask`.
    pub git_policy: String,
    /// Автопуть включён: задача сама идёт до Done.
    pub auto: bool,
    /// Состояние автопути словами: «идёт сама», «ждёт проверки», «вольётся сама»…
    pub auto_flow: Option<String>,
    /// Задача Redmine.
    #[serde(default)]
    pub redmine: Option<i64>,
    /// Поля задачи сборки владельца ([`crate::ext::TaskExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::TaskExt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkTaskDetail {
    #[serde(flatten)]
    pub task: WorkTask,
    pub note_body: Option<String>,
    pub commits: BTreeMap<String, Vec<CommitInfo>>,
    pub dirty_files: BTreeMap<String, Vec<String>>,
    /// История задачи своей доски (переходы, итоги агента, сообщения).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<crate::board::store::HistoryEntry>>,
}

// ---------- удалённый доступ ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub last_seen: Option<String>,
    pub last_ip: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleStatus {
    pub installed: bool,
    pub running: bool,
    pub dns_name: Option<String>,
    pub serve_url: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInfo {
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushInfo {
    pub subscriptions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub enabled: bool,
    pub port: u16,
    pub lan_urls: Vec<String>,
    pub tailscale: TailscaleStatus,
    pub devices: Vec<DeviceInfo>,
    pub pairing: Option<PairingInfo>,
    pub push: PushInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub remote: bool,
    pub device: Option<DeviceInfo>,
    pub push_key: Option<String>,
}

// ---------- лимиты ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    pub utilization: Option<f64>,
    pub status: Option<String>,
    pub reset_at: Option<String>,
}

/// Окно лимита сверх 5 ч и недели: недельное по модели (`7d_opus`, `7d_sonnet`…), если Anthropic
/// его присылает. `key` — часть имени заголовка между `Unified-` и `-Utilization`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedLimitWindow {
    pub key: String,
    pub utilization: Option<f64>,
    pub status: Option<String>,
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cooldown {
    pub model: Option<String>,
    pub until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Overage {
    pub status: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentBucket {
    pub time: String,
    pub success: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitAccount {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub disabled: bool,
    pub failed: i64,
    pub cooldowns: Vec<Cooldown>,
    pub status: Option<String>,
    pub representative: Option<String>,
    pub five_hour: LimitWindow,
    pub seven_day: LimitWindow,
    /// Прочие окна (недельные по модели); пусто — Anthropic их не прислал.
    #[serde(default)]
    pub other_windows: Vec<NamedLimitWindow>,
    pub overage: Overage,
    pub observed_at: Option<String>,
    pub recent: Vec<RecentBucket>,
    /// CLIProxy цифр не прислал — показаны последние известные (`observed_at` — когда они были живыми).
    #[serde(default)]
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsInfo {
    pub ok: bool,
    pub error: Option<String>,
    pub observed_at: Option<String>,
    pub accounts: Vec<LimitAccount>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn desk_event_json() {
        let e = DeskEvent::TasksChanged { source: ChangeSource::Vault, project: None };
        assert_eq!(serde_json::to_value(&e).unwrap(), json!({"type":"tasks-changed","source":"vault"}));
        assert_eq!(serde_json::to_value(DeskEvent::SessionsChanged).unwrap(), json!({"type":"sessions-changed"}));
    }
}
