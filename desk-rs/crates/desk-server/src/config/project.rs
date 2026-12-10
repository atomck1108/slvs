use std::path::Path;

use serde_json::Value;

use super::*;

/// Redmine записи проекта: `redmine: true` (старый вид — общий `redmineUrl`, поиск ключа по-старому)
/// или `{ "enabled", "url"?, "envFallback"? }`. → (включён, адрес, поиск ключа по-старому).
pub fn redmine_of(raw: &Value) -> (bool, Option<String>, bool) {
    match raw.get("redmine") {
        Some(Value::Bool(b)) => (*b, None, true),
        Some(v @ Value::Object(_)) => (
            v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            get_str(v, "url").map(str::trim).filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('/').to_string()),
            v.get("envFallback").and_then(Value::as_bool).unwrap_or(false),
        ),
        _ => (false, None, false),
    }
}

fn dir_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// `repos` проекта: строки-пути (старый вид) и объекты `{name?, path, host?, url?}`.
pub fn parse_repos(v: Option<&Value>, home: &Path) -> Vec<ProjectRepo> {
    let mut out: Vec<ProjectRepo> = Vec::new();
    for item in v.and_then(Value::as_array).into_iter().flatten() {
        let (path, name, remote) = match item {
            Value::String(s) => (s.clone(), None, None),
            Value::Object(_) => {
                let kind = match get_str(item, "host") {
                    Some("gitlab") => Some(HostKind::Gitlab),
                    Some("github") => Some(HostKind::Github),
                    _ => None,
                };
                let remote = get_str(item, "url").and_then(|u| RepoRemote::parse(u, kind));
                (get_str(item, "path").unwrap_or("").to_string(), get_str(item, "name").filter(|s| !s.is_empty()).map(String::from), remote)
            }
            _ => continue,
        };
        if path.trim().is_empty() {
            continue;
        }
        let path = resolve_path(path.trim(), home);
        let name = name.unwrap_or_else(|| dir_name(&path));
        if out.iter().any(|r| r.path == path) {
            continue;
        }
        out.push(ProjectRepo { name, path, remote });
    }
    out
}

/// Репозиторий по умолчанию (`defaultRepo`: имя или папка) — первым в списке.
pub(super) fn default_repo_first(list: &mut [ProjectRepo], default: Option<&str>) {
    if let Some(i) = default.and_then(|d| list.iter().position(|r| r.name == d || r.path == d)) {
        list[..=i].rotate_right(1);
    }
}

/// Репозитории проекта из папки `reposRoot`: git-репозитории первого уровня (без `ignoreRepos`), по имени
/// папки. Пусто, если папки нет или она сама git-репозиторий (тогда репозиторий — она).
pub fn root_repos(root: &str, ignore: &[String]) -> Vec<ProjectRepo> {
    if Path::new(root).join(".git").exists() {
        return Vec::new();
    }
    crate::git::list_repos(Some(root), &[])
        .into_iter()
        .filter(|r| !ignore.contains(&r.name))
        .map(|r| ProjectRepo { name: r.name, path: r.path, remote: None })
        .collect()
}

/// Общее для разбора записей проектов.
pub(super) struct ProjectCtx<'a> {
    pub(super) vault_path: &'a str,
    pub(super) home: &'a Path,
    /// Адрес Redmine для записей со старым `redmine: true`.
    pub(super) redmine_url: &'a str,
    /// Запись из хранилища: id главного проекта допустим.
    pub(super) from_store: bool,
    /// `ignoreRepos`: папки `reposRoot`, которые не репозитории проекта.
    pub(super) ignore: &'a [String],
    /// Язык текстов ошибок, которые видит страница настроек.
    pub(super) lang: crate::i18n::Lang,
}

/// id проекта: латиница в нижнем регистре, цифры, `-`.
pub fn valid_project_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(super) fn work_project(raw: &Value, ctx: &ProjectCtx) -> anyhow::Result<WorkProject> {
    let (vault_path, home) = (ctx.vault_path, ctx.home);
    let rp = |p: &str| resolve_path(p, home);
    let id = get_str(raw, "id").unwrap_or("").to_string();
    if !valid_project_id(&id) || (id == crate::projects::MAIN_PROJECT && !ctx.from_store) {
        anyhow::bail!("{}: {id}", ctx.lang.tr("Некорректный id проекта", "Invalid project id"));
    }
    let mut repo_list = parse_repos(raw.get("repos"), home);
    // Старый `github: "owner/name"` — удалённый первого репозитория, если у него свой не указан.
    let github_key = get_str(raw, "github").filter(|s| !s.is_empty()).map(String::from);
    if let (Some(g), Some(first)) = (&github_key, repo_list.first_mut()) {
        if first.remote.is_none() {
            first.remote = Some(RepoRemote { kind: HostKind::Github, host: "github.com".into(), path: g.clone() });
        }
    }
    default_repo_first(&mut repo_list, get_str(raw, "defaultRepo"));
    let github = github_key.or_else(|| {
        repo_list.iter().filter_map(|r| r.remote.as_ref()).find(|r| r.kind == HostKind::Github && r.host == "github.com").map(|r| r.path.clone())
    });
    // `taskSources.github: false` — issues и PR GitHub проекта не подтягиваются.
    let github = github.filter(|_| raw["taskSources"].get("github").and_then(Value::as_bool) != Some(false));
    let (redmine, redmine_url, redmine_env_fallback) = redmine_of(raw);
    let repos_root = get_str(raw, "reposRoot").filter(|s| !s.is_empty()).map(rp);
    let main = repo_list.first().map(|r| r.path.clone()).or(repos_root.clone());
    // Без своих `repos` — git-репозитории первого уровня в `reposRoot` (рабочая папка — сама `reposRoot`).
    if repo_list.is_empty() {
        if let Some(root) = &repos_root {
            repo_list = root_repos(root, ctx.ignore);
            default_repo_first(&mut repo_list, get_str(raw, "defaultRepo"));
        }
    }
    let repos: Vec<String> = repo_list.iter().map(|r| r.path.clone()).collect();
    let claude_v = raw.get("claude").unwrap_or(&Value::Null);
    let cwd = get_str(claude_v, "cwd")
        .filter(|s| !s.is_empty())
        .map(rp)
        .or(main)
        .unwrap_or_else(|| path_string(home));
    let notes_dir = get_str(raw, "notesDir").map(String::from);
    let extra = str_list(claude_v.get("additionalDirectories"))
        .map(|l| l.iter().map(|d| rp(d)).collect::<Vec<_>>())
        .unwrap_or_else(|| {
            let mut v = repos.clone();
            v.extend(repos_root.clone());
            v.push(vault_scope(vault_path, notes_dir.as_deref()));
            v
        });
    let inside = format!("{cwd}{}", std::path::MAIN_SEPARATOR);
    let additional_directories = dedup(extra)
        .into_iter()
        .filter(|d| *d != cwd && !d.starts_with(&inside) && exists(d))
        .collect();
    // `agtx`: true (первый репозиторий), путь или `{ "path"? }`.
    // Папка прежней доски agtx — только для импорта её задач (`legacyAgtx.agtx` после переноса).
    let agtx_raw = raw.get("agtx").filter(|v| !v.is_null()).or_else(|| raw.get("legacyAgtx").and_then(|l| l.get("agtx")));
    let agtx = match agtx_raw {
        Some(Value::Bool(true)) => repos.first().cloned(),
        Some(Value::String(s)) => Some(rp(s)),
        Some(v @ Value::Object(_)) => get_str(v, "path").filter(|s| !s.is_empty()).map(rp).or_else(|| repos.first().cloned()),
        _ => None,
    };
    let autonomy = get_str(raw, "autonomy");
    Ok(WorkProject {
        name: get_str(raw, "name").map(String::from).unwrap_or_else(|| id.clone()),
        id,
        repos_root,
        repos,
        repo_list,
        github,
        agtx,
        bugs_file: get_str(raw, "bugsFile").filter(|s| !s.is_empty()).map(rp),
        notes_dir,
        git: if get_str(raw, "git") == Some("ask") { GitPolicy::Ask } else { GitPolicy::Merge },
        autonomy: matches!(autonomy, Some("project" | "all")),
        autonomy_all: autonomy == Some("all"),
        claude: ProjectClaude {
            cwd,
            additional_directories,
            model: get_str(claude_v, "model").filter(|s| !s.is_empty()).map(String::from),
        },
        redmine,
        prod_mcp: raw.get("prodMcp").and_then(Value::as_bool).unwrap_or(false),
        auto_complete: raw.get("autoComplete").and_then(Value::as_bool),
        mr_links: raw.get("mrLinks").and_then(Value::as_bool).unwrap_or(true),
        redmine_url: redmine.then(|| redmine_url.unwrap_or_else(|| ctx.redmine_url.to_string())),
        redmine_env_fallback,
        redmine_api_key: None,
    })
}
