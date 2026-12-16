//! Состояние сервера: конфиг и все сервисы (то, что в TS было модулями-синглтонами).

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock, Weak};

use async_trait::async_trait;

use crate::bothub_usage::Bothub;
use crate::cursor_usage::Cursor;
use crate::claude_api::{ChatAttachment, ClaudeHost, SharedBackend, StubBackend, TurnTokens};
use crate::config::{DeskConfig, Env, Paths};
use crate::devices::Devices;
use crate::git::GitService;
use crate::github::Github;
use crate::limits::Limits;
use crate::models::Models;
use crate::obsidian::Obsidian;
use crate::projects::list_projects;
use crate::push::Push;
use crate::redmine::Redmine;
use crate::types::{DeskEvent, PushMessage};
use crate::util::Bus;

pub struct Desk {
    pub paths: Paths,
    /// Конфиг на сейчас: подменяется целиком, когда меняются проекты (`project_store.rs`), без перезапуска.
    /// Читать через [`Desk::config`]; ссылку на снимок не держать через `.await` дольше нужного.
    config: RwLock<Arc<DeskConfig>>,
    pub env: Arc<dyn Env + Send + Sync>,
    pub bus: Bus,
    pub git: GitService,
    pub redmine: Redmine,
    pub obsidian: Obsidian,
    pub github: Github,
    pub devices: Devices,
    pub push: Push,
    pub limits: Limits,
    pub models: Models,
    /// Провайдеры без денег или квоты (`provider_health.rs`).
    pub provider_health: Arc<crate::provider_health::ProviderHealth>,
    /// Прослойка и учёт расхода BotHub.
    pub bothub: Arc<Bothub>,
    /// Учёт токенов моделей Cursor.
    pub cursor: Cursor,
    /// Ходы по (проект, модель): «Чаще всего в проекте» в выборе модели.
    pub model_usage: crate::model_usage::ModelUsage,
    /// «Ждут решения»: запросы разрешения из всех сессий.
    pub approvals: crate::approvals::Approvals,
    pub http: reqwest::Client,
    claude: RwLock<SharedBackend>,
    pub remote_listening: AtomicBool,
    /// `router.allowPaid` сейчас: из конфига при старте, дальше — переключатель в карточке
    /// «Запасные модели» (`POST /api/models/fallback/paid`) без перезапуска панели.
    allow_paid: AtomicBool,
    /// Обновление из клона исходников.
    pub updater: Arc<crate::update::Updater>,
    /// Остановка Claude на пороге лимита и продолжение после сброса.
    pub claude_stop: Arc<crate::claude_stop::ClaudeStop>,
    /// Автоматическое переключение моделей (`failover.rs`).
    pub failover: Arc<crate::failover::Failover>,
    /// MCP-серверы только для Bothub (ClickHouse, Postgres, Grafana прода).
    pub prod_mcp: crate::prod_mcp::ProdMcps,
    /// Redmine остальных проектов со своим Redmine (первый — [`Desk::redmine`]); пересобирается
    /// вместе с конфигом ([`Desk::set_config`]).
    redmine_extra: RwLock<HashMap<String, Arc<Redmine>>>,
    /// Страница настроек проектов: снимок хранилища на момент запуска (`project_store.rs`).
    pub settings: crate::project_store::SettingsRuntime,
    /// MCP проекта: свои серверы у каждого проекта, их ведут владелец и куратор (`project_mcp/`).
    pub project_mcp: crate::project_mcp::ProjectMcp,
    /// Проверка безопасности скиллов и MCP перед карточкой владельцу (`security_scan.rs`).
    pub scanner: crate::security_scan::Scanner,
    /// MCP «web» для всех сессий: поиск в интернете и чтение страниц (`web_mcp/`).
    pub web_mcp: crate::web_mcp::WebMcp,
    /// Модели агентов доски: настройки досок, модели задач, решения маршрутизатора.
    pub task_models: Arc<crate::task_models::TaskModels>,
    /// Своя доска: задачи, куратор, MCP доски (`board/`).
    pub board: Arc<crate::board::Board>,
    /// Удаление старых чатов: окно отмены, кэш разбора транскриптов (`chats.rs`).
    pub chats: crate::chats::Chats,
    /// Страница задач из локального хранилища: кэш и фоновая синхронизация (`work_sync.rs`).
    pub work_sync: crate::work_sync::WorkSync,
    /// Последняя модель разговоров и проектов (`last_model.rs`).
    pub last_models: crate::last_model::LastModels,
    /// Продолжение работы после перезапуска (`resume.rs`).
    pub restart: crate::resume::RestartState,
    /// Карточки «Ждут решения» в Telegram (`telegram/`).
    pub telegram: Arc<crate::telegram::Telegram>,
    /// Токены внешних агентов для MCP доски (`board/external.rs`).
    pub external: crate::board::external::External,
    /// Секретные файлы через форму владельца (`secret_files.rs`): ожидающие запросы, без значений.
    pub secret_files: crate::secret_files::SecretFiles,
}

impl Desk {
    /// Можно ли брать модели с оплатой по факту (BotHub) для автоматического выбора (`router.allowPaid`).
    pub fn allow_paid(&self) -> bool {
        self.allow_paid.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_allow_paid(&self, on: bool) {
        self.allow_paid.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Конфиг на сейчас (снимок: после правки проектов следующий вызов вернёт новый).
    pub fn config(&self) -> Arc<DeskConfig> {
        self.config.read().unwrap().clone()
    }

    /// Подменить конфиг на лету (после сохранения проектов): Redmine новых проектов, событие во фронт.
    pub fn set_config(&self, config: DeskConfig) {
        let first = self.config().redmine_project().map(|p| p.id.clone());
        let extra = {
            let old = self.redmine_extra.read().unwrap();
            redmine_extra(&config, first.as_deref(), &self.paths, &self.env, Some(&old))
        };
        *self.redmine_extra.write().unwrap() = extra;
        *self.config.write().unwrap() = Arc::new(config);
        self.bus.emit(DeskEvent::ProjectsChanged);
    }

    /// Redmine проекта (`None` — у проекта Redmine выключен).
    pub fn redmine_for(&self, pid: &str) -> Option<RedmineRef<'_>> {
        if self.config().redmine_project().is_some_and(|p| p.id == pid) {
            return Some(RedmineRef::Main(&self.redmine));
        }
        self.redmine_extra.read().unwrap().get(pid).cloned().map(RedmineRef::Extra)
    }

    pub fn new(paths: Paths, config: DeskConfig, env: Arc<dyn Env + Send + Sync>) -> Arc<Desk> {
        let bus = Bus::new();
        let provider_health = Arc::new(crate::provider_health::ProviderHealth::load(&paths.data_dir));
        let prod_mcp = crate::prod_mcp::ProdMcps::new(&config, env.clone(), &paths.data_dir);
        let web_mcp = crate::web_mcp::WebMcp::new(config.web.clone(), &paths.data_dir, &*env);
        // MCP-сервер Redmine ищется в папках проекта с Redmine.
        let redmine_mcp = |p: Option<&crate::config::WorkProject>| match p {
            Some(p) => crate::prod_mcp::McpPaths::for_project(p, env.clone(), &paths.data_dir),
            None => crate::prod_mcp::McpPaths::from_desk(&config, env.clone(), &paths.data_dir),
        };
        let redmine = Redmine::new(&config, &paths, env.clone(), Some(redmine_mcp(config.redmine_project())));
        let first_redmine = config.redmine_project().map(|p| p.id.clone());
        let redmine_extra = RwLock::new(redmine_extra(&config, first_redmine.as_deref(), &paths, &env, None));
        let settings = crate::project_store::SettingsRuntime::new(&paths.data_dir);
        let project_mcp = crate::project_mcp::ProjectMcp::new(&paths.data_dir, env.clone());
        let scanner = crate::security_scan::Scanner::new(config.security.clone(), &paths.data_dir, config.claude.executable.clone());
        let desk = Arc::new(Desk {
            project_mcp,
            scanner,
            prod_mcp,
            redmine_extra,
            settings,
            web_mcp,
            bothub: Bothub::new(config.bothub.clone(), &paths.data_dir, bus.clone(), provider_health.clone(), Some(env.clone())),
            cursor: Cursor::new(config.cursor.clone(), &paths.data_dir),
            model_usage: crate::model_usage::ModelUsage::new(&paths.data_dir),
            approvals: crate::approvals::Approvals::new(bus.clone()),
            git: GitService::new(&config.repos_root, &config.ignore_repos),
            redmine,
            obsidian: Obsidian::new(&config.vault_path, &config.vault),
            github: Github::new(),
            devices: Devices::load(&paths.data_dir),
            push: Push::load(&paths.data_dir),
            limits: Limits::load(&paths.data_dir),
            models: Models::new(),
            provider_health,
            http: reqwest::Client::new(),
            claude: RwLock::new(Arc::new(StubBackend)),
            remote_listening: AtomicBool::new(false),
            allow_paid: AtomicBool::new(config.router.allow_paid),
            updater: {
                let u = crate::update::Updater::new(paths.data_dir.clone(), bus.clone(), crate::update::baked_commit());
                u.set_lang(config.lang);
                u
            },
            claude_stop: crate::claude_stop::ClaudeStop::load(config.claude_stop.clone(), &paths.data_dir),
            failover: crate::failover::Failover::load(config.failover.clone(), &paths.data_dir),
            board: {
                let b = crate::board::Board::new(&paths.data_dir);
                b.set_bus(bus.clone());
                b
            },
            chats: crate::chats::Chats::default(),
            work_sync: crate::work_sync::WorkSync::new(crate::task_progress::claude_config_dir(&*env)),
            task_models: crate::task_models::TaskModels::load(&paths.data_dir, config.claude_stop.agtx_fallback_model.clone(), config.router.enabled),
            last_models: crate::last_model::LastModels::load(&paths.data_dir),
            restart: crate::resume::RestartState::default(),
            telegram: crate::telegram::Telegram::load(&paths.data_dir, &*env),
            external: crate::board::external::External::load(&paths.data_dir),
            secret_files: Default::default(),
            bus,
            paths,
            config: RwLock::new(Arc::new(config)),
            env,
        });
        crate::model_router::set_spend_desk(&desk);
        desk
    }

    /// Текущий бэкенд Claude.
    pub fn claude(&self) -> SharedBackend {
        self.claude.read().unwrap().clone()
    }

    /// Подменить бэкенд (настоящая реализация из desk-claude).
    pub fn set_claude(&self, backend: SharedBackend) {
        *self.claude.write().unwrap() = backend;
    }

    /// Хост для бэкенда: сервисы панели без сильной ссылки на неё.
    pub fn host(self: &Arc<Self>) -> Arc<dyn ClaudeHost> {
        Arc::new(DeskHost { desk: Arc::downgrade(self) })
    }
}

/// Закрыть все живые сессии проекта, убранного из настроек (куратор, задачи, чаты). Сначала куратор
/// отвязывается от доски — закрытие не должно выглядеть как «куратор упал» и поднимать его снова.
pub async fn close_project_sessions(desk: &Desk, pid: &str) {
    let _ = desk.board.update(pid, |b| b.curator.session_id = None);
    let backend = desk.claude();
    let live = backend.active_sessions(Some(pid), crate::claude_api::TaskFilter::Any);
    for s in &live {
        backend.close_session(&s.id).await;
    }
    if !live.is_empty() {
        tracing::info!("проект {pid} убран: закрыто сессий — {}", live.len());
    }
}

/// Redmine проекта: основной (поле [`Desk::redmine`]) или одного из остальных.
pub enum RedmineRef<'a> {
    Main(&'a Redmine),
    Extra(Arc<Redmine>),
}

impl std::ops::Deref for RedmineRef<'_> {
    type Target = Redmine;
    fn deref(&self) -> &Redmine {
        match self {
            RedmineRef::Main(r) => r,
            RedmineRef::Extra(r) => r,
        }
    }
}

/// Redmine проектов со своим Redmine, кроме первого (`first` — он в [`Desk::redmine`]). Уже поднятые
/// для того же проекта (`old`) переиспользуются: вход и кэш не теряются при правке других проектов.
fn redmine_extra(config: &DeskConfig, first: Option<&str>, paths: &Paths, env: &Arc<dyn Env + Send + Sync>, old: Option<&HashMap<String, Arc<Redmine>>>) -> HashMap<String, Arc<Redmine>> {
    config
        .all_projects()
        .filter(|p| p.redmine && Some(p.id.as_str()) != first)
        .map(|p| {
            let keep = old.and_then(|o| o.get(&p.id)).cloned();
            let r = keep.unwrap_or_else(|| Arc::new(Redmine::for_project(p, paths, env.clone(), Some(crate::prod_mcp::McpPaths::for_project(p, env.clone(), &paths.data_dir)))));
            (p.id.clone(), r)
        })
        .collect()
}

struct DeskHost {
    desk: Weak<Desk>,
}

#[async_trait]
impl ClaudeHost for DeskHost {
    fn emit(&self, event: DeskEvent) {
        if let Some(d) = self.desk.upgrade() {
            d.bus.emit(event);
        }
    }
    fn invalidate_git(&self) {
        if let Some(d) = self.desk.upgrade() {
            d.git.invalidate();
        }
    }
    async fn notify(&self, message: PushMessage) {
        if let Some(d) = self.desk.upgrade() {
            d.push.notify(&message, None, false).await;
        }
    }
    fn project_name(&self, project_id: &str) -> String {
        self.desk
            .upgrade()
            .and_then(|d| list_projects(&d.config(), &HashMap::new()).into_iter().find(|p| p.id == project_id).map(|p| p.name))
            .unwrap_or_else(|| project_id.to_string())
    }
    fn attachment_from_path(&self, name: &str, path: &str) -> Option<ChatAttachment> {
        let d = self.desk.upgrade()?;
        crate::uploads::attachment_from_path(&d.paths.data_dir, name, path)
    }
    async fn approval_new(&self, request: crate::claude_api::ApprovalRequest) {
        if let Some(d) = self.desk.upgrade() {
            let name = self.project_name(&request.project_id);
            // У проектов с автопутём доски неопасное от агентов задач сначала решает куратор.
            crate::board::permits::on_new(&d, request, name).await;
        }
    }
    fn approval_resolved(&self, _session_id: &str, request_id: &str, status: crate::claude_api::PermissionStatus) {
        if let Some(d) = self.desk.upgrade() {
            crate::board::permits::forget(&d, request_id);
            crate::approvals::on_session_resolved(&d, request_id, status);
        }
    }
    fn provider_exhausted(&self, _session_id: &str, _project_id: &str, _model: Option<&str>, info: crate::claude_api::ProviderExhausted) {
        if let Some(d) = self.desk.upgrade() {
            if d.provider_health.mark(info, crate::provider_health::Source::Error) {
                d.bus.emit(DeskEvent::ProviderHealth);
            }
        }
    }
    fn failover(&self, session_id: &str, trigger: crate::failover::FailoverTrigger) {
        if let Some(d) = self.desk.upgrade() {
            let id = session_id.to_string();
            tokio::spawn(async move {
                let env = crate::failover_desk::DeskFailoverEnv::shared(&d);
                d.failover.on_trigger(env, &id, trigger).await;
            });
        }
    }
    fn turn_ended(&self, session_id: &str, is_error: bool) {
        if let Some(d) = self.desk.upgrade() {
            // Удачный ход — сорванная работа продолжилась сама: продолжать её автоматике не нужно.
            if !is_error {
                d.failover.turn_ok(session_id);
            }
        }
    }
    fn turn_usage(&self, usage: TurnTokens) {
        if let Some(d) = self.desk.upgrade() {
            // Ход закончился — у CLIProxy свежие цифры лимитов: сверить порог сразу.
            d.claude_stop.poke();
            d.model_usage.record(&usage.project_id, usage.model.as_deref());
            crate::board::metrics::on_turn(&d, &usage);
            // Модель, на которой ход прошёл, — «последняя» для этого разговора.
            if let Some(s) = d.claude().session(&usage.session_id) {
                d.last_models.record(usage.sdk_session_id.as_deref().or(s.sdk_session_id.as_deref()), &s.project_id, crate::last_model::role_key(&s), s.model.as_deref(), "turn");
            }
            // Ход с токенами — провайдер снова отвечает: отметка «исчерпан» по ошибке снимается.
            let route = crate::provider_health::route_key(usage.model.as_deref());
            if usage.output_tokens > 0 && d.provider_health.clear(route, Some(crate::provider_health::Source::Error)) {
                d.bus.emit(DeskEvent::ProviderHealth);
            }
            if let Some(session) = d.cursor.record_turn(usage) {
                d.bus.emit(DeskEvent::CursorUsage { session: Some(session) });
            }
        }
    }
}
