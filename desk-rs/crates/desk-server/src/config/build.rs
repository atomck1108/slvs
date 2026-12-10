use std::path::Path;

use serde_json::Value;

use super::*;

/// Собирает итоговый конфиг из слитых слоёв (чистая функция, кроме проверок существования папок).
pub fn build_config(merged: &Value, env: &dyn Env, desk_root: &Path) -> anyhow::Result<DeskConfig> {
    build_config_with(merged, None, env, desk_root)
}

/// Как [`build_config`], но проекты — из хранилища настроек (если оно есть), а не из `projects` и ключей
/// верхнего уровня. Общие для панели ключи (порт, волт, модели, доска, удалённый вход…) — по-прежнему из слоёв.
pub fn build_config_with(merged: &Value, store: Option<&StoreInput>, env: &dyn Env, desk_root: &Path) -> anyhow::Result<DeskConfig> {
    let home = env.home();
    let lang = crate::i18n::resolve(get_str(&merged["ui"], "lang"), env);
    let rp = |p: &str| resolve_path(p, &home);
    let parent = path_string(&normalize(&desk_root.join("..")));

    let repos_root = rp(&env.var("DESK_REPOS_ROOT").or_else(|| get_str(merged, "reposRoot").map(String::from)).unwrap_or_else(|| parent.clone()));
    let vault_path = rp(&env
        .var("DESK_VAULT")
        .or_else(|| get_str(merged, "vaultPath").map(String::from))
        .unwrap_or_else(|| "~/Documents/S.L.V.S.".into()));

    // harnessPath: null — без харнеса; не задан — папка над панелью.
    let harness_path = match env.var("DESK_HARNESS") {
        Some(h) => Some(Some(h)),
        None => match merged.get("harnessPath") {
            Some(Value::Null) => Some(None),
            Some(Value::String(s)) if !s.is_empty() => Some(Some(s.clone())),
            _ => None,
        },
    };
    let harness_path = match harness_path {
        Some(None) => None,
        Some(Some(p)) => Some(rp(&p)).filter(|p| is_harness(Path::new(p))),
        None => Some(parent.clone()).filter(|p| is_harness(Path::new(p))),
    };

    let vault_v = &merged["vault"];
    let vault = VaultLayout {
        tasks_dir: get_str(vault_v, "tasksDir").unwrap_or("Задачи").to_string(),
        projects_dir: get_str(vault_v, "projectsDir").unwrap_or("Проекты").to_string(),
        plan_file: get_str(vault_v, "planFile").unwrap_or("План работ.md").to_string(),
    };

    let claude_v = &merged["claude"];
    let cwd = get_str(claude_v, "cwd").filter(|s| !s.is_empty()).map(rp).unwrap_or_else(|| repos_root.clone());
    let extra = str_list(claude_v.get("additionalDirectories"))
        .map(|l| l.iter().map(|d| rp(d)).collect::<Vec<_>>())
        .unwrap_or_else(|| vec![repos_root.clone(), vault_scope(&vault_path, Some(&vault.tasks_dir))]);
    let additional_directories = dedup(extra).into_iter().filter(|d| *d != cwd && exists(d)).collect();
    let executable = env
        .var("CLAUDE_PATH")
        .or_else(|| get_str(claude_v, "executable").filter(|s| !s.is_empty()).map(rp));

    let project_hints = project_hints_of(&merged["projectHints"]);

    let redmine_url = env
        .var("REDMINE_URL")
        .or_else(|| get_str(merged, "redmineUrl").map(String::from))
        .unwrap_or_else(|| DEFAULT_REDMINE_URL.into())
        .trim_end_matches('/')
        .to_string();
    let ignore_repos = str_list(merged.get("ignoreRepos")).unwrap_or_else(|| {
        vec![desk_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]
    });

    let ctx = ProjectCtx { vault_path: &vault_path, home: &home, redmine_url: &redmine_url, from_store: store.is_some(), ignore: &ignore_repos, lang };
    let mut projects = Vec::new();
    let mut main_overrides = Value::Null;
    if let Some(st) = store {
        for raw in &st.projects {
            let mut p = work_project(raw, &ctx)?;
            p.redmine_api_key = st.secrets[&p.id]["redmineApiKey"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| Secret(s.into()));
            if projects.iter().any(|x: &WorkProject| x.id == p.id) {
                match lang {
                    crate::i18n::Lang::Ru => anyhow::bail!("Проект «{}» в хранилище дважды", p.id),
                    crate::i18n::Lang::En => anyhow::bail!("Project \"{}\" is in the store twice", p.id),
                }
            }
            projects.push(p);
        }
        if projects.is_empty() {
            anyhow::bail!("{}", lang.tr("В хранилище настроек нет проектов", "The settings store has no projects"));
        }
    } else {
        for raw in merged.get("projects").and_then(Value::as_array).into_iter().flatten() {
            if get_str(raw, "id") == Some(crate::projects::MAIN_PROJECT) {
                main_overrides = raw.clone();
                continue;
            }
            projects.push(work_project(raw, &ctx)?);
        }
    }

    let remote_v = merged.get("remote").unwrap_or(&Value::Null);
    let remote = RemoteConfig {
        enabled: if env.var("DESK_REMOTE").as_deref() == Some("0") {
            false
        } else {
            remote_v.get("enabled").and_then(Value::as_bool).unwrap_or(true)
        },
        host: get_str(remote_v, "host").unwrap_or("0.0.0.0").to_string(),
        port: parse_port(env.var("DESK_REMOTE_PORT"), remote_v.get("port"), 4318),
    };

    let mut claude = ClaudeConfig {
        cwd,
        additional_directories,
        executable,
        model: get_str(claude_v, "model").filter(|s| !s.is_empty()).map(String::from),
        models: model_options(claude_v.get("models")),
    };
    let (main_project, projects, redmine_board, board_project, vault, project_hints, redmine_url, redmine_api_key, projects_raw) = if let Some(st) = store {
        // Хранилище: Redmine (адрес, ключ, заметки по `vault`, подсказки) — у первого проекта с Redmine,
        // доска agtx по задачам Redmine — у первого проекта с Redmine и ключом `board`.
        let mut list = projects;
        let r_idx = list.iter().position(|p| p.redmine);
        let raw_of = |i: Option<usize>| i.map(|i| &st.projects[i]);
        let r_raw = raw_of(r_idx);
        let vault = r_raw.and_then(|r| r.get("vault")).filter(|v| v.is_object()).map(|v| vault_layout(v, &vault)).unwrap_or(vault);
        let hints = r_raw.and_then(|r| r.get("hints")).filter(|v| v.is_object()).map(project_hints_of).unwrap_or(project_hints);
        // `list` строится из `st.projects` по порядку (id уникальны), поэтому индексы совпадают.
        let b_idx = list.iter().zip(&st.projects).position(|(p, raw)| p.redmine && legacy_board(raw).is_some());
        let board = match b_idx {
            Some(i) => {
                let raw = &st.projects[i];
                let b_hints = raw.get("hints").filter(|v| v.is_object()).map(project_hints_of).unwrap_or_else(|| hints.clone());
                let root = list[i].repos_root.clone().unwrap_or_else(|| repos_root.clone());
                let agtx_v = legacy_board(raw).map_or(&Value::Null, |b| &b["agtx"]);
                let b = crate::redmine_board::from_config(agtx_v, &root, &b_hints, &ignore_repos, &home);
                // Без своих `repos` репозитории проекта — репозитории доски.
                // Найденные в `reposRoot` уступают репозиториям доски, если те есть.
                let own = raw.get("repos").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                if list[i].repo_list.is_empty() || (!own && !b.repos.is_empty()) {
                    let p = &mut list[i];
                    p.repo_list = b.repos.iter().map(|r| ProjectRepo { name: r.name.clone(), path: r.path.clone(), remote: None }).collect();
                    default_repo_first(&mut p.repo_list, get_str(raw, "defaultRepo"));
                    p.repos = p.repo_list.iter().map(|r| r.path.clone()).collect();
                }
                b
            }
            None => crate::redmine_board::from_config(&Value::Bool(false), &repos_root, &hints, &ignore_repos, &home),
        };
        // Доска задач Redmine — у проекта с Redmine (своя доска), даже если прежней доски agtx не было.
        let board_project = b_idx.or(r_idx).map(|i| list[i].id.clone());
        let (url, key) = match r_idx.map(|i| &list[i]) {
            Some(p) => {
                let env_url = p.redmine_env_fallback.then(|| env.var("REDMINE_URL")).flatten();
                (env_url.or_else(|| p.redmine_url.clone()).unwrap_or_else(|| redmine_url.clone()), p.redmine_api_key.as_ref().map(|k| k.0.clone()))
            }
            None => (redmine_url.clone(), None),
        };
        let main = list.remove(0);
        claude.cwd = main.claude.cwd.clone();
        claude.additional_directories = main.claude.additional_directories.clone();
        (main, list, board, board_project, vault, hints, url.trim_end_matches('/').to_string(), key, Value::Array(st.projects.clone()))
    } else {
        let board = crate::redmine_board::from_config(&merged[crate::ext::BOARD_KEY]["agtx"], &repos_root, &project_hints, &ignore_repos, &home);
        let key = get_str(merged, "redmineApiKey").map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let mut main = main_project(merged, &main_overrides, &claude, &repos_root, &board, &home);
        if main.redmine {
            main.redmine_url = Some(redmine_url.clone());
        }
        main.redmine_env_fallback = true;
        main.redmine_api_key = key.clone().map(Secret);
        let board_project = Some(main.id.clone());
        (main, projects, board, board_project, vault, project_hints, redmine_url, key, merged["projects"].clone())
    };
    Ok(DeskConfig {
        lang,
        port: parse_port(env.var("DESK_PORT"), merged.get("port"), 4317),
        repos_root,
        vault_path,
        vault,
        redmine_url,
        redmine_api_key,
        ignore_repos,
        harness_path,
        claude,
        project_hints,
        projects,
        main_project,
        remote,
        bothub: crate::bothub_usage::BothubConfig::from_config(&merged["bothubUsage"], env),
        cursor: crate::cursor_usage::CursorConfig::from_config(&merged["cursor"]),
        approvals: crate::approvals::ApprovalsConfig::from_config(&merged["notifications"]["approvals"]),
        claude_stop: crate::claude_stop::StopConfig::from_config(&merged["limits"]["claude"]),
        router: crate::model_router::RouterConfig::from_config(&merged["router"]),
        redmine_board,
        loop_guard: desk_claude::loop_guard::LoopGuardConfig::from_config(&merged["loopGuard"]),
        send_during_turn: desk_claude::SendDuringTurn::from_config(&merged["chat"]),
        board: crate::board::BoardConfig::from_config(&merged["board"], &merged["claude"], &home),
        web: crate::web_mcp::WebConfig::from_config(&merged["web"]),
        failover: crate::failover::FailoverConfig::from_config(&merged["models"]["fallback"], &projects_raw),
        mcp: crate::project_mcp::McpConfig::from_config(&merged["mcp"]),
        security: crate::security_scan::ScanConfig::from_config(&merged["security"]),
        resume: crate::resume::ResumeConfig::from_config(&merged["resume"]),
        board_project,
        from_store: store.is_some(),
    })
}

/// Прежняя доска agtx по задачам Redmine в записи проекта: `redmineBoard` (до переноса) или
/// `legacyAgtx.redmineBoard` (после, `project_store::upgrade`).
pub fn legacy_board(raw: &Value) -> Option<&Value> {
    raw.get("redmineBoard").filter(|v| v.is_object()).or_else(|| raw.get("legacyAgtx").and_then(|l| l.get("redmineBoard")).filter(|v| v.is_object()))
}

/// Адрес Redmine по умолчанию (без `redmineUrl` и `REDMINE_URL`): не задан — его вписывают в настройках проекта.
pub const DEFAULT_REDMINE_URL: &str = "";

/// `vault` (раскладка заметок задач Redmine) поверх значений по умолчанию.
fn vault_layout(v: &Value, base: &VaultLayout) -> VaultLayout {
    VaultLayout {
        tasks_dir: get_str(v, "tasksDir").unwrap_or(&base.tasks_dir).to_string(),
        projects_dir: get_str(v, "projectsDir").unwrap_or(&base.projects_dir).to_string(),
        plan_file: get_str(v, "planFile").unwrap_or(&base.plan_file).to_string(),
    }
}

pub(crate) fn project_hints_of(v: &Value) -> ProjectHints {
    ProjectHints {
        vectors: string_map(v.get("vectors")),
        redmine_projects: string_map(v.get("redmineProjects")),
        keywords: string_map(v.get("keywords")),
    }
}

fn model_options(v: Option<&Value>) -> Vec<ModelOption> {
    let Some(Value::Array(items)) = v else { return vec![] };
    let mut out: Vec<ModelOption> = Vec::new();
    for item in items {
        let (id, label) = match item {
            Value::String(s) => (s.trim().to_string(), None),
            Value::Object(_) => (
                get_str(item, "id").unwrap_or("").trim().to_string(),
                get_str(item, "label").map(str::trim).filter(|s| !s.is_empty()).map(String::from),
            ),
            _ => continue,
        };
        if !id.is_empty() && !out.iter().any(|m| m.id == id) {
            out.push(ModelOption { id, label });
        }
    }
    out
}

/// Главный проект из ключей верхнего уровня и его записи в `projects`, если она есть. По умолчанию —
/// проект с Redmine и MCP прода, задачи доски до Done — вручную.
fn main_project(merged: &Value, overrides: &Value, claude: &ClaudeConfig, repos_root: &str, board: &crate::redmine_board::BoardConfig, home: &Path) -> WorkProject {
    // Репозитории: свой `repos` в записи проекта (с удалёнными GitHub/GitLab), иначе — доски `redmineBoard.agtx`.
    let mut repo_list = parse_repos(overrides.get("repos"), home);
    if repo_list.is_empty() {
        repo_list = board.repos.iter().map(|r| ProjectRepo { name: r.name.clone(), path: r.path.clone(), remote: None }).collect();
    }
    default_repo_first(&mut repo_list, get_str(overrides, "defaultRepo"));
    let pick = |key: &str| overrides.get(key).filter(|v| !v.is_null()).or_else(|| merged.get(key));
    let autonomy = pick("autonomy").and_then(Value::as_str);
    let flag = |key: &str, default: bool| overrides.get(key).and_then(Value::as_bool).unwrap_or(default);
    WorkProject {
        id: crate::projects::MAIN_PROJECT.into(),
        name: get_str(overrides, "name").filter(|s| !s.is_empty()).unwrap_or(crate::ext::MAIN_PROJECT_NAME).to_string(),
        repos_root: Some(repos_root.to_string()),
        repos: repo_list.iter().map(|r| r.path.clone()).collect(),
        repo_list,
        github: None,
        agtx: None,
        bugs_file: None,
        notes_dir: None,
        git: if pick("git").and_then(Value::as_str) == Some("merge") { GitPolicy::Merge } else { GitPolicy::Ask },
        autonomy: matches!(autonomy, Some("project" | "all")),
        autonomy_all: autonomy == Some("all"),
        claude: ProjectClaude { cwd: claude.cwd.clone(), additional_directories: claude.additional_directories.clone(), model: claude.model.clone() },
        redmine: flag("redmine", true),
        prod_mcp: flag("prodMcp", true),
        auto_complete: Some(overrides.get("autoComplete").and_then(Value::as_bool).unwrap_or(false)),
        mr_links: flag("mrLinks", true),
        redmine_url: None,
        redmine_env_fallback: false,
        redmine_api_key: None,
    }
}
