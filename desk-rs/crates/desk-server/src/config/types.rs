use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitPolicy {
    Ask,
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectHints {
    pub vectors: BTreeMap<String, Vec<String>>,
    pub redmine_projects: BTreeMap<String, Vec<String>>,
    pub keywords: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultLayout {
    pub tasks_dir: String,
    pub projects_dir: String,
    pub plan_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeConfig {
    pub cwd: String,
    pub additional_directories: Vec<String>,
    pub executable: Option<String>,
    pub model: Option<String>,
    /// `claude.models`: модели, которые показываются в выборе всегда (в дополнение к CLIProxy).
    pub models: Vec<ModelOption>,
}

/// Модель из `claude.models` в конфиге: `{ "id": "gpt-5", "label": "GPT-5" }` или просто строка.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectClaude {
    pub cwd: String,
    pub additional_directories: Vec<String>,
    /// `claude.model` проекта: модель по умолчанию для его сессий (перекрывает общую).
    pub model: Option<String>,
}

/// Хостинг удалённого репозитория: от него зависит, чем открывать PR/MR (`gh` или `glab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Github,
    Gitlab,
}

impl HostKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HostKind::Github => "github",
            HostKind::Gitlab => "gitlab",
        }
    }
}

/// Удалённый репозиторий: хостинг, его адрес (`github.com`, `gitlab.com` или свой GitLab) и путь
/// `владелец/имя` (у GitLab — `группа/подгруппа/имя`). Токенов здесь нет: вход — у `gh`/`glab`/git на машине.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRemote {
    pub kind: HostKind,
    pub host: String,
    pub path: String,
}

impl RepoRemote {
    /// Разбор адреса remote: `https://host/a/b(.git)`, `git@host:a/b.git`, `ssh://git@host[:port]/a/b`.
    /// Вид — из `kind`, иначе по имени хоста (`gitlab` в имени — GitLab, иначе GitHub).
    pub fn parse(url: &str, kind: Option<HostKind>) -> Option<RepoRemote> {
        let url = url.trim();
        let rest = if let Some(r) = url.split_once("://").map(|(_, r)| r) {
            r.to_string()
        } else if let Some((user_host, path)) = url.split_once(':').filter(|(h, _)| !h.contains('/')) {
            format!("{user_host}/{path}")
        } else {
            url.to_string()
        };
        let rest = rest.rsplit_once('@').filter(|(u, _)| !u.contains('/')).map_or(rest.as_str(), |(_, r)| r);
        let (host, path) = rest.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        let path = path.trim_matches('/').trim_end_matches(".git").to_string();
        if host.is_empty() || !path.contains('/') {
            return None;
        }
        let kind = kind.unwrap_or(if host.contains("gitlab") { HostKind::Gitlab } else { HostKind::Github });
        Some(RepoRemote { kind, host, path })
    }

    /// Ссылка на репозиторий в браузере.
    pub fn web_url(&self) -> String {
        format!("https://{}/{}", self.host, self.path)
    }
}

/// Репозиторий проекта: имя (в `create_task(repo)` и на карточках), папка и удалённый (если известен).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRepo {
    pub name: String,
    pub path: String,
    pub remote: Option<RepoRemote>,
}

/// Значение `autonomy` проекта в конфиге: `all`, `project` или `ask`.
pub fn autonomy_str(p: &WorkProject) -> &'static str {
    match (p.autonomy, p.autonomy_all) {
        (true, true) => "all",
        (true, false) => "project",
        _ => "ask",
    }
}

/// Рабочий проект: репозитории, GitHub, реестр багов, заметки, свой Claude.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkProject {
    pub id: String,
    pub name: String,
    pub repos_root: Option<String>,
    /// Папки репозиториев (из `repos`, в том же порядке, по умолчанию — первым).
    pub repos: Vec<String>,
    /// `repos` целиком: имя, папка, удалённый GitHub/GitLab. Запись — строка-путь (как раньше) или
    /// `{ "name"?, "path", "host"?: "github"|"gitlab", "url"? }`; `defaultRepo` — имя репозитория по умолчанию.
    pub repo_list: Vec<ProjectRepo>,
    /// Issues и PR проекта на GitHub (`owner/name`): `github`, иначе первый репозиторий с GitHub.
    pub github: Option<String>,
    /// Папка прежней доски agtx (`agtx` / `legacyAgtx.agtx`): одна из папок доски проекта и
    /// источник однократного импорта задач agtx (`board/migrate.rs`).
    pub agtx: Option<String>,
    pub bugs_file: Option<String>,
    pub notes_dir: Option<String>,
    pub git: GitPolicy,
    /// `autonomy: "project"` — в рамках папок проекта Claude действует без карточек разрешения.
    /// `"all"` — тоже, и ещё уровень [`WorkProject::autonomy_all`].
    pub autonomy: bool,
    /// `autonomy: "all"` — «всё, кроме опасного»: сомнительное без карточки, к владельцу только опасное.
    pub autonomy_all: bool,
    pub claude: ProjectClaude,
    /// `redmine: true` — задачи проекта из Redmine (ключ задачи — номер Redmine), заметки — по `vault`
    /// верхнего уровня, на карточках доски — ссылки Redmine.
    /// У Bothub — да (см. [`main_project`]).
    pub redmine: bool,
    /// `prodMcp: true` — сессиям проекта MCP прода только для чтения: ClickHouse, Postgres, Grafana
    /// из импорта Cursor/Claude (`prod_mcp/`). У Bothub — да.
    pub prod_mcp: bool,
    /// `autoComplete` проекта: задачи доски сами идут до Done (только при git `merge`); `None` — как
    /// `board.autoComplete`. У Bothub — `false`.
    pub auto_complete: Option<bool>,
    /// `mrLinks: false` — у проекта нет MR/PR: влитая ветка и есть результат, ссылку владельцу
    /// не дают (у S.L.V.S. — `false`, у остальных — по умолчанию `true`).
    pub mr_links: bool,
    /// Адрес Redmine проекта (`redmine: { "enabled": true, "url": … }`); `None` — Redmine у проекта выключен.
    pub redmine_url: Option<String>,
    /// Ключ Redmine ищется и по-старому (`REDMINE_API_KEY`, `keys.env`, MCP Redmine, `REDMINE_URL`) —
    /// у проекта, перенесённого из старого конфига.
    pub redmine_env_fallback: bool,
    /// Ключ API Redmine из хранилища секретов (`project-secrets.json`); наружу не отдаётся.
    pub redmine_api_key: Option<Secret>,
}

/// Секрет (ключ, пароль): в `Debug` и журналах — звёздочки.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskConfig {
    pub port: u16,
    /// Язык интерфейса и ответов агентов владельцу (`ui.lang` или локаль системы, `i18n.rs`).
    pub lang: crate::i18n::Lang,
    pub repos_root: String,
    pub vault_path: String,
    pub vault: VaultLayout,
    pub redmine_url: String,
    pub redmine_api_key: Option<String>,
    pub ignore_repos: Vec<String>,
    pub harness_path: Option<String>,
    pub claude: ClaudeConfig,
    pub project_hints: ProjectHints,
    /// Проекты из списка `projects` (без главного, см. [`DeskConfig::main_project`]).
    pub projects: Vec<WorkProject>,
    /// Главный проект: первый проект хранилища или, без хранилища, проект с Redmine из ключей верхнего
    /// уровня (`git`, `autonomy`, `claude`, `redmineBoard.agtx`, `vault`, `redmineUrl`); запись `projects`
    /// с его id ([`crate::projects::MAIN_PROJECT`]) перекрывает настройки
    /// (`name`, `git`, `autonomy`, `redmine`, `prodMcp`, `autoComplete`). Особых правил по id в коде
    /// нет: он отличается от остальных только этими настройками.
    pub main_project: WorkProject,
    pub remote: RemoteConfig,
    /// Учёт расхода BotHub (прослойка `/relay/bothub/v1`).
    pub bothub: crate::bothub_usage::BothubConfig,
    /// Учёт токенов моделей Cursor (ключ `cursor`).
    pub cursor: crate::cursor_usage::CursorConfig,
    /// Уведомления «Ждут решения» (`notifications.approvals`).
    pub approvals: crate::approvals::ApprovalsConfig,
    /// Остановка Claude на пороге лимита (`limits.claude`).
    pub claude_stop: crate::claude_stop::StopConfig,
    /// Модель-маршрутизатор задач доски (`router`, `model_router.rs`).
    pub router: crate::model_router::RouterConfig,
    /// Репозитории прежней доски agtx по задачам Redmine (`redmineBoard.agtx`, `redmine_board.rs`).
    pub redmine_board: crate::redmine_board::BoardConfig,
    /// Защита от петли в ходе Claude (`loopGuard`, `desk_claude::loop_guard`).
    pub loop_guard: desk_claude::loop_guard::LoopGuardConfig,
    /// Сообщение во время хода: сразу в CLI или в очередь панели (`chat.sendDuringTurn`).
    pub send_during_turn: desk_claude::SendDuringTurn,
    /// Доска проектов (`board`, `board/mod.rs`).
    pub board: crate::board::BoardConfig,
    /// Поиск в интернете и чтение страниц для всех сессий (`web`, `web_mcp/`).
    pub web: crate::web_mcp::WebConfig,
    /// Автоматическое переключение моделей (`models.fallback`, `failover.rs`).
    pub failover: crate::failover::FailoverConfig,
    /// MCP проекта (`mcp`, `project_mcp/`).
    pub mcp: crate::project_mcp::McpConfig,
    /// Проверка безопасности скиллов и MCP (`security`, `security_scan.rs`).
    pub security: crate::security_scan::ScanConfig,
    /// Продолжение работы после перезапуска (`resume`, `resume.rs`).
    pub resume: crate::resume::ResumeConfig,
    /// Проект с Redmine, чья доска принимает задачи Redmine («На доску», `redmine_board.rs`).
    pub board_project: Option<String>,
    /// Проекты загружены из хранилища настроек панели (`DATA_DIR/projects.json`), а не из файла конфига.
    pub from_store: bool,
}

/// Где лежит панель и её изменяемые данные.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Корень панели (`workspaCE/`): `desk.config.json`, `scripts/`, `web/dist`.
    pub desk_root: PathBuf,
    /// `~/.config/slvs` (или `DESK_DATA_DIR`): сессии, устройства, push, личный конфиг.
    pub data_dir: PathBuf,
    /// Собранный фронт.
    pub web_dist: PathBuf,
}

/// Проекты из хранилища настроек панели (`project_store.rs`): записи и секреты.
#[derive(Debug, Clone, Default)]
pub struct StoreInput {
    /// Записи проектов по порядку (первый — главный).
    pub projects: Vec<Value>,
    /// `{ "<id>": { "redmineApiKey": … } }`.
    pub secrets: Value,
}

impl DeskConfig {
    /// Модель по умолчанию для сессий проекта: `claude.model` проекта, иначе общая.
    pub fn default_model(&self, project_id: &str) -> Option<String> {
        self.project(project_id).and_then(|p| p.claude.model.clone()).or_else(|| self.claude.model.clone())
    }

    /// Проект по id: главный или из `projects`.
    pub fn project(&self, id: &str) -> Option<&WorkProject> {
        self.all_projects().find(|p| p.id == id)
    }

    /// Все проекты: главный первым, потом `projects`.
    pub fn all_projects(&self) -> impl Iterator<Item = &WorkProject> {
        std::iter::once(&self.main_project).chain(self.projects.iter())
    }

    /// id всех проектов (главный первым).
    pub fn project_ids(&self) -> Vec<String> {
        self.all_projects().map(|p| p.id.clone()).collect()
    }

    /// Проект, чьи задачи — задачи Redmine (`redmine: true`), первый из таких.
    pub fn redmine_project(&self) -> Option<&WorkProject> {
        self.all_projects().find(|p| p.redmine)
    }

    /// Проект по умолчанию для старых запросов без `project` — главный.
    pub fn default_project_id(&self) -> &str {
        &self.main_project.id
    }
}
