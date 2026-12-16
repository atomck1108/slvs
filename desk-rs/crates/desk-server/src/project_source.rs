//! Новый проект из папки на диске или из ссылки GitHub/GitLab (`POST /api/settings/projects`, поле `source`).
//!
//! * `folder` — путь к папке; если это git-репозиторий, он становится репозиторием проекта (адрес — из
//!   `origin`, если это GitHub/GitLab).
//! * `github` / `gitlab` — ссылка (`https://…` или `git@…`) и папка для клона (по умолчанию
//!   `~/Projects/<имя репозитория>`). Папка уже есть и это тот же репозиторий — берётся она, без клонирования.
//!   Необязательный токен уходит только в этот `git clone` заголовком `http.extraHeader` (через переменные
//!   окружения процесса git, не через аргументы): ни в `.git/config`, ни в адрес `origin` он не попадает.
//!   Токен GitLab сохраняется секретом проекта `gitlabToken`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

use crate::app::ApiError;
use crate::config::{self, HostKind, RepoRemote};

/// Сколько ждать клонирования.
const CLONE_TIMEOUT: Duration = Duration::from_secs(600);

/// Готовая запись проекта и секрет, который надо сохранить после записи хранилища.
pub struct NewProject {
    pub entry: Value,
    pub secret: Option<(&'static str, String)>,
}

fn err(status: u16, msg: impl Into<String>) -> ApiError {
    ApiError::new(status, msg)
}

/// Латинский id из названия (кириллица транслитерируется); пустой результат — `project`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let t: &str = match c {
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' | 'ё' => "e", 'ж' => "zh", 'з' => "z",
            'и' | 'й' => "i", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r",
            'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h", 'ц' => "c", 'ч' => "ch", 'ш' | 'щ' => "sh",
            'ы' => "y", 'э' => "e", 'ю' => "yu", 'я' => "ya", 'ь' | 'ъ' => "",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "-",
        };
        if t == "-" && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push_str(t);
    }
    let out: String = out.trim_matches('-').chars().take(40).collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "project".into()
    } else {
        out
    }
}

/// `id`, не занятый другими проектами: `base`, `base-2`, `base-3`…
pub fn free_id(base: &str, taken: &[String]) -> String {
    let base = slug(base);
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        let suffix = format!("-{n}");
        id = format!("{}{suffix}", base.chars().take(40 - suffix.len()).collect::<String>().trim_end_matches('-'));
        n += 1;
    }
    id
}

fn base_name(path: &str) -> String {
    Path::new(path.trim_end_matches('/')).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Заголовок `Authorization` для токена: GitHub — `x-access-token`, GitLab — `oauth2`.
pub fn auth_header(kind: HostKind, token: &str) -> String {
    let user = match kind {
        HostKind::Github => "x-access-token",
        HostKind::Gitlab => "oauth2",
    };
    format!("Authorization: Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{token}")))
}

/// Понятный текст ошибки `git clone`; токен из вывода вырезается.
pub fn clone_error(stderr: &str, token: Option<&str>) -> String {
    let mut text = stderr.trim().to_string();
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        text = text.replace(t, "***");
    }
    let low = text.to_lowercase();
    let denied = ["authentication failed", "could not read username", "terminal prompts disabled", "repository not found", "http 401", "http 403", "error: 401", "error: 403", "permission denied", "access denied", "invalid username or password"];
    if denied.iter().any(|d| low.contains(d)) {
        return "Не удалось скачать репозиторий: он закрытый или такого нет — нужен токен или вход в git (SSH-ключ, gh auth login / glab auth login)".into();
    }
    if low.contains("host key verification failed") {
        return "Не удалось скачать репозиторий: сервер не в known_hosts — один раз подключитесь к нему из терминала (ssh -T git@хост)".into();
    }
    if low.contains("could not resolve host") || low.contains("unable to access") && low.contains("resolve") {
        return "Не удалось скачать репозиторий: нет связи с сервером (проверьте адрес и сеть)".into();
    }
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
    format!("git clone не удался: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" · "))
}

/// `git clone <url> <dir>` без вопросов в терминале, с таймаутом. Токен — только в окружении этого процесса.
pub async fn clone_repo(url: &str, dir: &Path, auth: Option<(HostKind, &str)>) -> Result<(), ApiError> {
    let mut cmd = desk_claude::command::tokio_command("git");
    cmd.args(["clone", "--quiet", "--", url]).arg(dir).stdin(std::process::Stdio::null()).kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    if let Some((kind, token)) = auth.filter(|(_, t)| !t.is_empty()) {
        cmd.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "http.extraHeader").env("GIT_CONFIG_VALUE_0", auth_header(kind, token));
    }
    let token = auth.map(|(_, t)| t);
    let out = tokio::time::timeout(CLONE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| err(504, "Клонирование заняло больше 10 минут и остановлено — склонируйте репозиторий в терминале и добавьте проект как «Папка на диске»"))?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => err(500, "git не установлен (нет в PATH)"),
            _ => err(500, format!("git clone: {e}")),
        })?;
    if !out.status.success() {
        return Err(err(400, clone_error(&String::from_utf8_lossy(&out.stderr), token)));
    }
    Ok(())
}

async fn origin_of(dir: &Path) -> Option<String> {
    let remote = crate::board::gitops::remote_name(dir, None).await;
    crate::board::gitops::git(dir, &["remote", "get-url", &remote]).await.ok().map(|u| u.trim().to_string()).filter(|u| !u.is_empty())
}

fn repo_entry(name: &str, path: &str, remote: Option<&RepoRemote>) -> Value {
    let mut v = json!({ "name": name, "path": path });
    if let Some(r) = remote {
        v["host"] = json!(r.kind.as_str());
        v["url"] = json!(r.web_url());
    }
    v
}

fn project_entry(id: &str, name: &str, repo: Option<Value>, cwd: &str) -> Value {
    let mut e = json!({
        "id": id,
        "name": name,
        "repos": [],
        "git": "ask",
        "autonomy": "ask",
        "mcpPerTask": crate::board::mcp_pick::AUTO,
        "claude": { "cwd": cwd },
    });
    if let Some(r) = repo {
        e["defaultRepo"] = r["name"].clone();
        e["repos"] = json!([r]);
    }
    e
}

fn same_repo(a: &RepoRemote, b: &RepoRemote) -> bool {
    a.host == b.host && a.path.eq_ignore_ascii_case(&b.path)
}

/// Запись нового проекта по телу запроса. `taken` — id существующих проектов.
pub async fn build(b: &Value, home: &Path, taken: &[String]) -> Result<NewProject, ApiError> {
    let text = |k: &str| b[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let kind = match b["source"].as_str() {
        Some("folder") => None,
        Some("github") => Some(HostKind::Github),
        Some("gitlab") => Some(HostKind::Gitlab),
        _ => return Err(err(400, "Источник проекта: folder, github или gitlab")),
    };
    let given_id = text("id");
    if let Some(id) = &given_id {
        if !config::valid_project_id(id) {
            return Err(err(400, "id проекта: латиница в нижнем регистре, цифры и «-», до 40 знаков"));
        }
        if taken.contains(id) {
            return Err(err(409, format!("Проект «{id}» уже есть")));
        }
    }
    let finish = |name: String, repo: Option<Value>, cwd: &str| {
        let id = given_id.clone().unwrap_or_else(|| free_id(&name, taken));
        project_entry(&id, text("name").as_deref().unwrap_or(&name), repo, cwd)
    };

    let Some(kind) = kind else {
        // Папка не указана — `~/Projects/<id>` из названия; указанной нет — создаётся.
        let path = match text("path") {
            Some(p) => p,
            None => {
                let name = text("name").ok_or_else(|| err(400, "Укажите папку или название проекта"))?;
                format!("~/Projects/{}", given_id.clone().unwrap_or_else(|| free_id(&name, taken)))
            }
        };
        let dir = PathBuf::from(config::resolve_path(&path, home));
        if dir.exists() && !dir.is_dir() {
            return Err(err(400, format!("Это файл, а не папка: {}", dir.display())));
        }
        std::fs::create_dir_all(&dir).map_err(|e| err(400, format!("Не создать папку {}: {e}", dir.display())))?;
        let path = config::path_string(&dir);
        let name = base_name(&path);
        let repo = if dir.join(".git").exists() {
            let remote = origin_of(&dir).await.and_then(|u| RepoRemote::parse(&u, None));
            Some(repo_entry(&name, &path, remote.as_ref()))
        } else {
            None
        };
        return Ok(NewProject { entry: finish(name, repo, &path), secret: None });
    };

    let url = text("url").ok_or_else(|| err(400, "Укажите ссылку на репозиторий"))?;
    let token = text("token");
    let local = url.starts_with('/') || url.starts_with("file://");
    let remote = RepoRemote::parse(&url, Some(kind));
    if remote.is_none() && !local {
        return Err(err(400, "Не разобрать ссылку: нужна вида https://github.com/владелец/репозиторий или git@github.com:владелец/репозиторий.git"));
    }
    let repo_name = remote.as_ref().map_or_else(|| base_name(url.trim_end_matches(".git")), |r| base_name(&r.path));
    let dir = PathBuf::from(config::resolve_path(&text("dir").unwrap_or_else(|| format!("~/Projects/{repo_name}")), home));
    let path = config::path_string(&dir);

    let have_git = dir.join(".git").exists();
    if have_git {
        let origin = origin_of(&dir).await.and_then(|u| RepoRemote::parse(&u, Some(kind)));
        match (&origin, &remote) {
            (Some(o), Some(r)) if same_repo(o, r) => {}
            _ => return Err(err(409, format!("Папка {path} уже занята другим репозиторием — выберите другую папку"))),
        }
    } else {
        if dir.exists() && std::fs::read_dir(&dir).map_err(|e| err(400, format!("{path}: {e}")))?.next().is_some() {
            return Err(err(409, format!("Папка {path} не пуста — выберите другую или добавьте её как «Папка на диске»")));
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| err(500, format!("Не создать {}: {e}", parent.display())))?;
        }
        // С токеном — только https (токен работает по https); без — ссылка как есть (SSH-ключи, gh/glab).
        let clone_url = match (&token, &remote) {
            (Some(_), Some(r)) => format!("https://{}/{}.git", r.host, r.path),
            _ => url.clone(),
        };
        clone_repo(&clone_url, &dir, token.as_deref().map(|t| (kind, t))).await?;
    }
    let secret = (kind == HostKind::Gitlab).then(|| token.clone()).flatten().map(|t| ("gitlabToken", t));
    let entry = finish(repo_name.clone(), Some(repo_entry(&repo_name, &path, remote.as_ref())), &path);
    Ok(NewProject { entry, secret })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let out = desk_claude::command::std_command("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// Локальный голый репозиторий с одним коммитом.
    fn bare(root: &Path) -> PathBuf {
        let (bare, work) = (root.join("origin.git"), root.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        sh(root, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        sh(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "a").unwrap();
        sh(&work, &["add", "-A"]);
        sh(&work, &["commit", "-q", "-m", "first"]);
        sh(&work, &["push", "-q", bare.to_str().unwrap(), "main"]);
        bare
    }

    #[test]
    fn slug_handles_cyrillic_and_empty() {
        assert_eq!(slug("Мой проект"), "moi-proekt");
        assert_eq!(slug("  Hello, World!  "), "hello-world");
        assert_eq!(slug("ъь"), "project");
        assert_eq!(slug("日本語"), "project");
        assert!(config::valid_project_id(&slug(&"я".repeat(80))));
        assert_eq!(free_id("Мой проект", &["moi-proekt".into(), "moi-proekt-2".into()]), "moi-proekt-3");
    }

    #[test]
    fn clone_errors_are_readable_and_hide_token() {
        let m = clone_error("fatal: could not read Username for 'https://github.com': terminal prompts disabled", None);
        assert!(m.contains("закрытый") && m.contains("токен"), "{m}");
        let m = clone_error("remote: HTTP Basic: Access denied\nfatal: Authentication failed for 'https://gitlab.com/a/b.git/'", Some("s3cret"));
        assert!(m.contains("токен"));
        let m = clone_error("fatal: weird s3cret problem", Some("s3cret"));
        assert!(!m.contains("s3cret") && m.contains("***"), "{m}");
        assert!(auth_header(HostKind::Github, "T").starts_with("Authorization: Basic "));
    }

    #[tokio::test]
    async fn folder_with_git_repo_becomes_project_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("мой-репо");
        std::fs::create_dir_all(&dir).unwrap();
        sh(&dir, &["init", "-q", "-b", "main"]);
        sh(&dir, &["remote", "add", "origin", "git@github.com:acme/widgets.git"]);
        let b = json!({ "source": "folder", "path": dir.to_str().unwrap() });
        let p = build(&b, tmp.path(), &[]).await.unwrap();
        assert_eq!(p.entry["id"], "moi-repo");
        assert_eq!(p.entry["name"], "мой-репо");
        assert_eq!(p.entry["claude"]["cwd"], dir.to_str().unwrap());
        let repo = &p.entry["repos"][0];
        assert_eq!(repo["path"], dir.to_str().unwrap());
        assert_eq!(repo["host"], "github");
        assert_eq!(repo["url"], "https://github.com/acme/widgets");
        // Папки нет — создаётся; без пути — `~/Projects/<id из названия>`; без git репозиториев нет.
        let missing = tmp.path().join("новая/папка");
        build(&json!({ "source": "folder", "path": missing.to_str().unwrap() }), tmp.path(), &[]).await.unwrap();
        assert!(missing.is_dir());
        let p = build(&json!({ "source": "folder", "name": "Мой проект" }), tmp.path(), &[]).await.unwrap();
        assert_eq!(p.entry["id"], "moi-proekt");
        assert!(tmp.path().join("Projects/moi-proekt").is_dir(), "{}", p.entry);
        assert!(build(&json!({ "source": "folder" }), tmp.path(), &[]).await.is_err());
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let p = build(&json!({ "source": "folder", "path": plain.to_str().unwrap(), "name": "Простой" }), tmp.path(), &["plain".into()]).await.unwrap();
        assert_eq!(p.entry["repos"].as_array().unwrap().len(), 0);
        assert_eq!((p.entry["id"].as_str().unwrap(), p.entry["name"].as_str().unwrap()), ("plain-2", "Простой"));
    }

    #[tokio::test]
    async fn clone_from_local_bare_and_reuse_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = bare(tmp.path());
        let dest = tmp.path().join("clone/origin");
        let b = json!({ "source": "github", "url": origin.to_str().unwrap(), "dir": dest.to_str().unwrap(), "token": "tok-123" });
        let p = build(&b, tmp.path(), &[]).await.unwrap();
        assert!(dest.join("a.txt").is_file());
        assert_eq!(p.entry["repos"][0]["path"], dest.to_str().unwrap());
        assert_eq!(p.entry["claude"]["cwd"], dest.to_str().unwrap());
        assert!(p.secret.is_none(), "токен GitHub не сохраняется");
        let cfg = std::fs::read_to_string(dest.join(".git/config")).unwrap();
        assert!(!cfg.contains("tok-123") && !cfg.contains("extraHeader"), "{cfg}");
        // Папка уже есть и это тот же репозиторий — берётся она (ссылка на github с тем же origin).
        let sh_url = "https://github.com/acme/origin";
        sh(&dest, &["remote", "set-url", "origin", sh_url]);
        let b = json!({ "source": "github", "url": "git@github.com:acme/origin.git", "dir": dest.to_str().unwrap() });
        let p = build(&b, tmp.path(), &["origin".into()]).await.unwrap();
        assert_eq!(p.entry["id"], "origin-2");
        assert_eq!(p.entry["repos"][0]["url"], sh_url);
        // Другой репозиторий в той же папке — отказ.
        let b = json!({ "source": "github", "url": "https://github.com/acme/other", "dir": dest.to_str().unwrap() });
        assert!(build(&b, tmp.path(), &[]).await.err().unwrap().message().contains("занята"));
    }

    #[tokio::test]
    async fn clone_failure_is_reported_and_gitlab_token_is_a_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let b = json!({ "source": "gitlab", "url": "/нет/такого.git", "dir": tmp.path().join("x").to_str().unwrap() });
        let e = build(&b, tmp.path(), &[]).await.err().unwrap();
        assert!(e.message().contains("git clone"), "{}", e.message());
        let bad = build(&json!({ "source": "github", "url": "что-то" }), tmp.path(), &[]).await.err().unwrap();
        assert!(bad.message().contains("Не разобрать"), "{}", bad.message());
        let origin = bare(tmp.path());
        let dest = tmp.path().join("g");
        let b = json!({ "source": "gitlab", "url": origin.to_str().unwrap(), "dir": dest.to_str().unwrap(), "token": " glpat-1 " });
        let p = build(&b, tmp.path(), &[]).await.unwrap();
        assert_eq!(p.secret, Some(("gitlabToken", "glpat-1".to_string())));
    }
}
