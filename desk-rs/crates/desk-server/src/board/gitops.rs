//! git для задач доски: worktree на задачу, слияние в рабочую ветку, PR.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail};

pub use crate::git::remote_name;

/// `git -C <dir> <args>`; ошибка — с выводом git.
pub async fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    run("git", dir, args, Duration::from_secs(120)).await
}

pub async fn run(program: &str, dir: &Path, args: &[&str], timeout: Duration) -> anyhow::Result<String> {
    let mut cmd = desk_claude::command::tokio_command(program);
    cmd.current_dir(dir).args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| anyhow!("{program} {}: таймаут", args.join(" ")))?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => anyhow!("{program} не установлен (нет в PATH)"),
            _ => anyhow::Error::from(e),
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let so = String::from_utf8_lossy(&out.stdout);
        bail!("{program} {}: {}", args.join(" "), format!("{}\n{}", err.trim(), so.trim()).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Текущая ветка репозитория (рабочая ветка проекта); `None` — detached HEAD.
pub async fn current_branch(repo: &Path) -> Option<String> {
    git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.ok().filter(|b| !b.is_empty())
}

/// Строка в `.git/info/exclude` (общем для всех worktree).
pub async fn exclude(repo: &Path, pattern: &str) -> anyhow::Result<()> {
    let common = git(repo, &["rev-parse", "--git-common-dir"]).await?;
    let common = if Path::new(&common).is_absolute() { PathBuf::from(common) } else { repo.join(common) };
    let file = common.join("info").join("exclude");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.lines().any(|l| l.trim() == pattern) {
        std::fs::create_dir_all(file.parent().unwrap())?;
        let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
        std::fs::write(&file, format!("{text}{sep}{pattern}\n"))?;
    }
    Ok(())
}

/// Папка worktree задач репозитория — вне его дерева (`DATA_DIR/worktrees/<проект>/<репозиторий>`):
/// внутри репозитория линтеры, `tsconfig` и поиск `node_modules` подхватывали файлы основной копии.
pub fn worktrees_dir(data_dir: &Path, pid: &str, repo_name: &str) -> PathBuf {
    data_dir.join("worktrees").join(crate::uploads::safe_segment(pid)).join(crate::uploads::safe_segment(repo_name))
}

/// Прежнее место worktree задачи (`<repo>/.slvs/worktrees/<name>`): начатые там задачи продолжаются там же.
fn legacy_worktree(repo: &Path, name: &str) -> Option<PathBuf> {
    Some(repo.join(".slvs").join("worktrees").join(name)).filter(|p| p.join(".git").exists())
}

/// Worktree задачи: `<root>/<name>` на ветке `branch` (`None` — `task/<name>`) от `base`. Уже есть
/// (и на прежнем месте в репозитории) — возвращается как есть; ветка есть, а папки нет (worktree
/// убрали) — папка заводится заново.
pub async fn ensure_worktree_as(repo: &Path, root: &Path, name: &str, branch: Option<&str>, base: &str) -> anyhow::Result<(String, PathBuf)> {
    let branch = branch.map(String::from).unwrap_or_else(|| format!("task/{name}"));
    if let Some(p) = legacy_worktree(repo, name) {
        return Ok((branch, p));
    }
    let path = root.join(name);
    if path.join(".git").exists() {
        return Ok((branch, path));
    }
    std::fs::create_dir_all(root)?;
    let _ = git(repo, &["worktree", "prune"]).await;
    let p = path.to_string_lossy().into_owned();
    let exists = git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok();
    if exists {
        git(repo, &["worktree", "add", &p, &branch]).await?;
    } else {
        git(repo, &["worktree", "add", "-b", &branch, &p, base]).await?;
    }
    Ok((branch, path))
}

/// Worktree для уже существующей ветки (задача пришла из agtx со своей веткой).
pub async fn ensure_branch_worktree(repo: &Path, root: &Path, name: &str, branch: &str) -> anyhow::Result<PathBuf> {
    if let Some(p) = legacy_worktree(repo, name) {
        return Ok(p);
    }
    let path = root.join(name);
    if path.join(".git").exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(root)?;
    let _ = git(repo, &["worktree", "prune"]).await;
    git(repo, &["worktree", "add", &path.to_string_lossy(), branch]).await?;
    Ok(path)
}

/// Ветка есть в репозитории.
pub async fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok()
}

/// Ветка уже целиком в `base` (влита).
pub async fn merged_into(repo: &Path, base: &str, branch: &str) -> bool {
    branch_exists(repo, branch).await && git(repo, &["merge-base", "--is-ancestor", branch, base]).await.is_ok()
}

/// Убрать worktree (ветка остаётся). Незакоммиченные правки — ошибка, папка не трогается.
pub async fn remove_worktree(repo: &Path, path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        let _ = git(repo, &["worktree", "prune"]).await;
        return Ok(());
    }
    let p = path.to_string_lossy().into_owned();
    git(repo, &["worktree", "remove", &p]).await.map(|_| ())
}

/// Незакоммиченные файлы worktree.
pub async fn dirty(dir: &Path) -> Vec<String> {
    git(dir, &["status", "--porcelain"]).await.map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

/// Коммитов в ветке задачи сверх базы.
pub async fn ahead(repo: &Path, base: &str, branch: &str) -> usize {
    git(repo, &["rev-list", "--count", &format!("{base}..{branch}")]).await.ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// Сводка изменений ветки задачи против базы.
pub async fn diff_stat(repo: &Path, base: &str, branch: &str) -> String {
    git(repo, &["diff", "--stat", &format!("{base}...{branch}")]).await.unwrap_or_default()
}

/// Влить ветку задачи в рабочую ветку проекта (`--no-ff`) в основном дереве. Основное дерево
/// должно стоять на этой ветке и быть чистым; конфликт — слияние отменяется.
pub async fn merge(repo: &Path, base: &str, branch: &str, message: &str) -> anyhow::Result<String> {
    match current_branch(repo).await {
        Some(b) if b == base => {}
        Some(b) => bail!("Основное дерево {} на ветке {b}, а задача вливается в {base}: переключите ветку или влейте сами.", repo.display()),
        None => bail!("Основное дерево {} не на ветке (detached HEAD).", repo.display()),
    }
    let dirty: Vec<String> = dirty(repo).await;
    if !dirty.is_empty() {
        bail!("В {} есть незакоммиченные правки ({}): влейте после коммита.", repo.display(), dirty.len());
    }
    match git(repo, &["merge", "--no-ff", "-m", message, branch]).await {
        Ok(out) => Ok(out),
        Err(e) => {
            let _ = git(repo, &["merge", "--abort"]).await;
            bail!("Слияние не прошло, отменено: {e:#}")
        }
    }
}

/// Хостинг репозитория: из настроек проекта, иначе по адресу удалённого ([`remote_name`]; `None` у обоих — GitHub, как раньше).
pub async fn remote_kind(repo: &Path, configured: Option<&crate::config::RepoRemote>) -> crate::config::HostKind {
    if let Some(r) = configured {
        return r.kind;
    }
    let remote = remote_name(repo, None).await;
    let url = git(repo, &["remote", "get-url", &remote]).await.unwrap_or_default();
    crate::config::RepoRemote::parse(&url, None).map_or(crate::config::HostKind::Github, |r| r.kind)
}

/// Команда открытия PR/MR ветки задачи: `gh pr create` у GitHub, `glab mr create` у GitLab.
pub fn pr_command(kind: crate::config::HostKind, base: &str, branch: &str, title: &str, body: &str) -> (&'static str, Vec<String>) {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match kind {
        crate::config::HostKind::Github => ("gh", v(&["pr", "create", "--base", base, "--head", branch, "--title", title, "--body", body])),
        crate::config::HostKind::Gitlab => {
            ("glab", v(&["mr", "create", "--source-branch", branch, "--target-branch", base, "--title", title, "--description", body, "--yes"]))
        }
    }
}
