//! Проверка клона: git fetch и сравнение коммитов.

use super::*;

pub(super) async fn git(repo: &Path, args: &[&str], timeout: Duration) -> anyhow::Result<String> {
    run_cmd(
        "git",
        args,
        Some(repo),
        &[("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never"), ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")],
        timeout,
    )
    .await
    .map(|s| s.trim_end().to_string())
}

pub(super) const SHORT: Duration = Duration::from_secs(20);

pub(super) async fn count(repo: &Path, range: &str) -> usize {
    count_args(repo, &[range]).await
}

pub(super) async fn count_args(repo: &Path, revs: &[&str]) -> usize {
    let mut args = vec!["rev-list", "--count"];
    args.extend_from_slice(revs);
    git(repo, &args, SHORT).await.ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub(super) async fn commits(repo: &Path, revs: &[&str]) -> Vec<UpdateCommit> {
    let n = format!("-n{MAX_COMMITS}");
    let mut args = vec!["log", n.as_str(), "--format=%H%x1f%s"];
    args.extend_from_slice(revs);
    let log = git(repo, &args, SHORT).await.unwrap_or_default();
    log.lines().filter_map(|l| l.split_once('\x1f')).map(|(sha, subject)| UpdateCommit { sha: sha.to_string(), subject: subject.to_string() }).collect()
}

/// Незакоммиченные правки, ветка и HEAD клона.
pub(super) async fn local_state(repo: &Path, r: &mut CheckResult) {
    r.dirty = git(repo, &["status", "--porcelain", "--untracked-files=no"], SHORT).await.map(|s| !s.trim().is_empty()).unwrap_or(false);
    r.head_branch = git(repo, &["symbolic-ref", "--short", "-q", "HEAD"], SHORT).await.ok().filter(|s| !s.is_empty());
    r.head = git(repo, &["rev-parse", "HEAD"], SHORT).await.unwrap_or_default();
}

/// Проверка клона: `fetch`, затем сравнение с установленным коммитом. Без `origin` — только локальные
/// коммиты клона после установленной сборки. Ошибки — в `error`, не паника.
pub async fn check_repo(repo: &Path, branch: &str, current: &str, lang: Lang) -> CheckResult {
    let mut r = CheckResult {
        current: current.to_string(),
        branch: branch.to_string(),
        repo: repo.to_string_lossy().into_owned(),
        checked_at: Some(iso_now()),
        ..Default::default()
    };
    if !repo.join(".git").exists() {
        r.error = Some(match lang {
            Lang::Ru => format!("Нет клона исходников: {}", repo.display()),
            Lang::En => format!("The source clone is missing: {}", repo.display()),
        });
        return r;
    }
    match git(repo, &["remote", "get-url", "origin"], SHORT).await {
        Ok(url) if !url.trim().is_empty() => r.origin_url = url.trim().to_string(),
        _ => {
            // Установка из архива: без fetch, только локальные коммиты клона после установленной сборки.
            r.no_origin = true;
            local_state(repo, &mut r).await;
            if !current.is_empty() && git(repo, &["cat-file", "-e", &format!("{current}^{{commit}}")], SHORT).await.is_ok() {
                let range = format!("{current}..HEAD");
                r.local_count = count(repo, &range).await;
                r.local_commits = commits(repo, &[&range]).await;
                r.available = r.local_count > 0;
            } else {
                r.available = !current.is_empty() && !r.head.is_empty() && !r.head.starts_with(current);
            }
            return r;
        }
    }
    let remote_ref = format!("refs/remotes/origin/{branch}");
    if let Err(e) = git(repo, &["fetch", "--quiet", "origin", &format!("+refs/heads/{branch}:{remote_ref}")], Duration::from_secs(90)).await {
        r.error = Some(format!("git fetch: {e:#}"));
    }
    let latest = match git(repo, &["rev-parse", "--verify", "-q", &format!("{remote_ref}^{{commit}}")], SHORT).await {
        Ok(s) if !s.is_empty() => s,
        _ => {
            r.error.get_or_insert_with(|| match lang {
                Lang::Ru => format!("Нет ветки origin/{branch}"),
                Lang::En => format!("No branch origin/{branch}"),
            });
            return r;
        }
    };
    r.latest = latest.clone();
    local_state(repo, &mut r).await;
    r.behind_local = count(repo, &format!("HEAD..{latest}")).await;
    let ahead = count(repo, &format!("{latest}..HEAD")).await;
    r.diverged = ahead > 0 && r.behind_local > 0;
    let known = !current.is_empty() && git(repo, &["cat-file", "-e", &format!("{current}^{{commit}}")], SHORT).await.is_ok();
    if known {
        let range = format!("{current}..{latest}");
        r.count = count(repo, &range).await;
        r.commits = commits(repo, &[&range]).await;
        // Локальное: в HEAD, но не в установленной сборке и не в origin.
        let (not_cur, not_latest) = (format!("^{current}"), format!("^{latest}"));
        let local = ["HEAD", not_cur.as_str(), not_latest.as_str()];
        r.local_count = count_args(repo, &local).await;
        r.local_commits = commits(repo, &local).await;
        r.available = r.count > 0 || r.local_count > 0;
    } else {
        // Коммит установки неизвестен клону (переписанная история) — обновление есть, списка нет.
        r.local_count = ahead;
        r.local_commits = commits(repo, &[&format!("{latest}..HEAD")]).await;
        r.available = (!current.starts_with(&latest) && latest != current) || ahead > 0;
    }
    r
}
