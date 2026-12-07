//! Снимок репозиториев (кэш 15 с), состояние веток, fetch — порт `git.ts`. Работает через `git`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::bail;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;

use crate::types::{BranchState, CommitInfo};
use crate::util::{iso, map_limit, TtlCache};

/// Запуск внешней команды с таймаутом; ошибка — как у `execFile` (`Command failed: …` + stderr).
pub async fn run_cmd(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    timeout: Duration,
) -> anyhow::Result<String> {
    let mut cmd = desk_claude::command::tokio_command(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("spawn {program} ENOENT"),
        Err(e) => bail!("spawn {program}: {e}"),
    };
    let out = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(r) => r?,
        Err(_) => bail!("Command failed: {program} {} (таймаут {} с)", args.join(" "), timeout.as_secs()),
    };
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let err = CmdError {
            message: format!("Command failed: {program} {}\n{}", args.join(" "), stderr.trim_end()),
            stdout,
            stderr: stderr.into_owned(),
        };
        return Err(err.into());
    }
    Ok(stdout)
}

/// Ошибка команды с её выводом (tailscale печатает причину в stdout).
#[derive(Debug)]
pub struct CmdError {
    pub message: String,
    pub stdout: String,
    pub stderr: String,
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CmdError {}

async fn git(cwd: &Path, args: &[&str], timeout_ms: u64) -> anyhow::Result<String> {
    let mut full = vec!["-c", "core.quotepath=false"];
    full.extend_from_slice(args);
    // Фоновые команды не должны брать index.lock и спрашивать пароль.
    run_cmd(
        "git",
        &full,
        Some(cwd),
        &[("GIT_OPTIONAL_LOCKS", "0"), ("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never")],
        Duration::from_millis(timeout_ms),
    )
    .await
}

/// Имя удалённого рабочего репозитория: remote из upstream базовой ветки (`<base>@{u}`), иначе
/// единственный remote, иначе `origin`. Без `base` — upstream текущей ветки, затем develop/main/master.
/// Самообновление S.L.V.S. (`update.rs`) этим не пользуется: там `origin` намеренный.
pub async fn remote_name(repo: &Path, base: Option<&str>) -> String {
    let list = git(repo, &["remote"], 20_000).await.unwrap_or_default();
    let remotes: Vec<&str> = list.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
    let candidates: &[&str] = match &base {
        Some(b) => std::slice::from_ref(b),
        None => &["HEAD", "develop", "main", "master"],
    };
    for b in candidates {
        let spec = format!("{b}@{{u}}");
        if let Ok(up) = git(repo, &["rev-parse", "--abbrev-ref", &spec], 20_000).await {
            if let Some(r) = remote_of_upstream(up.trim(), &remotes) {
                return r.to_string();
            }
        }
    }
    match remotes.as_slice() {
        [only] => only.to_string(),
        _ => "origin".into(),
    }
}

/// Remote из upstream `remote/ветка` (имя remote может содержать `/` — берётся самое длинное совпадение).
fn remote_of_upstream<'a>(upstream: &str, remotes: &[&'a str]) -> Option<&'a str> {
    remotes.iter().copied().filter(|r| upstream.strip_prefix(r).is_some_and(|rest| rest.starts_with('/'))).max_by_key(|r| r.len())
}

#[derive(Debug, Clone)]
pub struct LocalBranch {
    pub name: String,
    pub hash: String,
    pub upstream: Option<String>,
    pub track: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Default)]
pub struct RepoSnapshot {
    pub name: String,
    pub path: String,
    /// Имя удалённого ([`remote_name`]; пусто — `origin`).
    pub remote: String,
    pub remote_url: Option<String>,
    pub base: Option<String>,
    pub current_branch: Option<String>,
    pub dirty_files: Vec<String>,
    pub locals: BTreeMap<String, LocalBranch>,
    pub remotes: BTreeSet<String>,
    pub merge_subjects: Vec<String>,
    pub last_fetch: Option<String>,
    pub error: Option<String>,
    pub(crate) branch_cache: Mutex<HashMap<String, BranchState>>,
}

impl RepoSnapshot {
    /// Имя удалённого репозитория (`origin`, если не определено).
    pub fn remote(&self) -> &str {
        if self.remote.is_empty() {
            "origin"
        } else {
            &self.remote
        }
    }
}

pub type Snapshots = Arc<Vec<Arc<RepoSnapshot>>>;

static TASK_ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:^|[/_-])(\d{4,6})(?:[-_/]|$)").unwrap());

/// Номер задачи из имени ветки: feat/12345-preset-model-icon → 12345.
pub fn task_id_from_branch(branch: &str) -> Option<i64> {
    // В JS lookahead не съедает разделитель; здесь ищем по позициям, чтобы «1234-5678» нашёл 1234.
    TASK_ID_RE.captures(branch).and_then(|c| c[1].parse().ok())
}

static SSH_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^git@([^:]+):(.+?)(?:\.git)?$").unwrap());

pub fn web_url_of(remote: Option<&str>) -> Option<String> {
    let remote = remote?;
    if let Some(c) = SSH_RE.captures(remote) {
        return Some(format!("https://{}/{}", &c[1], &c[2]));
    }
    let mut url = url::Url::parse(remote).ok()?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let s = url.to_string();
    Some(s.strip_suffix(".git").map(String::from).unwrap_or(s))
}

pub fn parse_refs(output: &str, remote: &str) -> (BTreeMap<String, LocalBranch>, BTreeSet<String>) {
    let remote_prefix = format!("refs/remotes/{remote}/");
    let mut locals = BTreeMap::new();
    let mut remotes = BTreeSet::new();
    for line in output.split('\n') {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\0').collect();
        let get = |i: usize| parts.get(i).copied().unwrap_or("");
        let reference = get(0);
        if let Some(name) = reference.strip_prefix("refs/heads/") {
            locals.insert(
                name.to_string(),
                LocalBranch {
                    name: name.to_string(),
                    hash: get(1).to_string(),
                    upstream: Some(get(2)).filter(|s| !s.is_empty()).map(String::from),
                    track: get(3).to_string(),
                    date: get(4).to_string(),
                    subject: get(5).to_string(),
                },
            );
        } else if let Some(name) = reference.strip_prefix(remote_prefix.as_str()) {
            if name != "HEAD" {
                remotes.insert(name.to_string());
            }
        }
    }
    (locals, remotes)
}

async fn scan_repo_at(name: String, repo_path: String) -> RepoSnapshot {
    let mut snap = RepoSnapshot { name, path: repo_path.clone(), ..Default::default() };
    let p = Path::new(&repo_path);
    let result: anyhow::Result<()> = async {
        snap.remote = remote_name(p, None).await;
        let remote_refs = format!("refs/remotes/{}", snap.remote);
        let fmt = "--format=%(refname)%00%(objectname:short)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(committerdate:iso-strict)%00%(subject)";
        let refs_args = ["for-each-ref", fmt, "refs/heads", remote_refs.as_str()];
        let url_args = ["remote", "get-url", snap.remote.as_str()];
        let (refs, current, status, remote) = tokio::join!(
            git(p, &refs_args, 20_000),
            git(p, &["branch", "--show-current"], 20_000),
            git(p, &["status", "--porcelain=v1", "--untracked-files=normal"], 20_000),
            git(p, &url_args, 20_000),
        );
        let (locals, remotes) = parse_refs(&refs?, &snap.remote);
        snap.locals = locals;
        snap.remotes = remotes;
        snap.current_branch = Some(current?.trim().to_string()).filter(|s| !s.is_empty());
        snap.dirty_files = status?
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(|l| l.chars().skip(3).collect())
            .collect();
        snap.remote_url = remote.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        snap.last_fetch = std::fs::metadata(p.join(".git").join("FETCH_HEAD"))
            .and_then(|m| m.modified())
            .ok()
            .map(|t| iso(chrono::DateTime::<chrono::Utc>::from(t)));
        let base = ["develop", "main", "master"].into_iter().find(|b| snap.remotes.contains(*b));
        snap.base = base.map(|b| format!("{}/{b}", snap.remote));
        if let Some(base) = &snap.base {
            let merges = git(p, &["log", base, "--merges", "--format=%s", "-n", "500"], 20_000).await?;
            snap.merge_subjects = merges.split('\n').filter(|s| !s.is_empty()).map(String::from).collect();
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        snap.error = Some(format!("{e:#}"));
    }
    snap
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub name: String,
    pub path: String,
}

/// Результат `git fetch` по репозиторию.
#[derive(Debug, Clone, Serialize)]
pub struct FetchResult {
    pub repo: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct GitService {
    repos_root: String,
    ignore: Vec<String>,
    cache: TtlCache<Snapshots>,
}

fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Репозитории рабочего проекта: все подпапки root с .git и явно перечисленные пути.
pub fn list_repos(root: Option<&str>, paths: &[String]) -> Vec<RepoRef> {
    let mut found: Vec<RepoRef> = Vec::new();
    if let Some(root) = root {
        if let Ok(entries) = std::fs::read_dir(root) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && is_repo(&p) {
                    found.push(RepoRef { name: e.file_name().to_string_lossy().into_owned(), path: p.to_string_lossy().into_owned() });
                }
            }
        }
    }
    for p in paths {
        if is_repo(Path::new(p)) && !found.iter().any(|r| r.path == *p) {
            let name = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            found.push(RepoRef { name, path: p.clone() });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

async fn fetch_list(repos: Vec<RepoRef>) -> Vec<FetchResult> {
    map_limit(repos, 3, |r| async move {
        let dir = Path::new(&r.path);
        let remote = remote_name(dir, None).await;
        match git(dir, &["fetch", "--prune", "--quiet", &remote], 120_000).await {
            Ok(_) => FetchResult { repo: r.name, ok: true, error: None },
            Err(e) => FetchResult {
                repo: r.name,
                ok: false,
                error: Some(format!("{e:#}").split('\n').next().unwrap_or("").to_string()),
            },
        }
    })
    .await
}

impl GitService {
    pub fn new(repos_root: &str, ignore: &[String]) -> GitService {
        GitService { repos_root: repos_root.to_string(), ignore: ignore.to_vec(), cache: TtlCache::new(Duration::from_secs(15)) }
    }

    /// Имена репозиториев в reposRoot.
    pub fn list_repo_names(&self) -> anyhow::Result<Vec<String>> {
        let mut names: Vec<String> = std::fs::read_dir(&self.repos_root)?
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !self.ignore.contains(n))
            .filter(|n| is_repo(&Path::new(&self.repos_root).join(n)))
            .collect();
        names.sort();
        Ok(names)
    }

    pub async fn scan_all(&self, fresh: bool) -> anyhow::Result<Snapshots> {
        let names = self.list_repo_names();
        let root = self.repos_root.clone();
        self.cache
            .get(
                "all",
                || async move {
                    let names = names?;
                    let snaps = map_limit(names, 4, |n| {
                        let path = Path::new(&root).join(&n).to_string_lossy().into_owned();
                        async move { Arc::new(scan_repo_at(n, path).await) }
                    })
                    .await;
                    Ok(Arc::new(snaps))
                },
                fresh,
            )
            .await
    }

    /// Снимок репозиториев рабочего проекта; кэш общий для всех проектов, ключ — id проекта.
    pub async fn scan_repos(&self, key: &str, repos: Vec<RepoRef>, fresh: bool) -> anyhow::Result<Snapshots> {
        self.cache
            .get(
                &format!("project:{key}"),
                || async move {
                    let snaps = map_limit(repos, 4, |r| async move { Arc::new(scan_repo_at(r.name, r.path).await) }).await;
                    Ok(Arc::new(snaps))
                },
                fresh,
            )
            .await
    }

    pub fn invalidate(&self) {
        self.cache.clear();
    }

    pub async fn fetch_all(&self) -> anyhow::Result<Vec<FetchResult>> {
        let repos = self
            .list_repo_names()?
            .into_iter()
            .map(|n| RepoRef { path: Path::new(&self.repos_root).join(&n).to_string_lossy().into_owned(), name: n })
            .collect();
        let r = fetch_list(repos).await;
        self.invalidate();
        Ok(r)
    }

    pub async fn fetch_repos(&self, repos: Vec<RepoRef>) -> Vec<FetchResult> {
        let r = fetch_list(repos).await;
        self.invalidate();
        r
    }
}

static AHEAD_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"ahead (\d+)").unwrap());
static BEHIND_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"behind (\d+)").unwrap());

pub fn parse_track(track: &str) -> (i64, i64) {
    let n = |re: &Regex| re.captures(track).and_then(|c| c[1].parse().ok()).unwrap_or(0);
    (n(&AHEAD_RE), n(&BEHIND_RE))
}

/// (hasUpstream, ahead, behind) текущей ветки.
pub fn current_branch_tracking(snap: &RepoSnapshot) -> (bool, i64, i64) {
    let local = snap.current_branch.as_ref().and_then(|b| snap.locals.get(b));
    let (ahead, behind) = parse_track(local.map(|l| l.track.as_str()).unwrap_or(""));
    (local.is_some_and(|l| l.upstream.is_some()), ahead, behind)
}

pub async fn branch_state(snap: &RepoSnapshot, branch: &str) -> anyhow::Result<BranchState> {
    if let Some(hit) = snap.branch_cache.lock().unwrap().get(branch) {
        return Ok(hit.clone());
    }
    let state = compute_branch_state(snap, branch).await?;
    snap.branch_cache.lock().unwrap().insert(branch.to_string(), state.clone());
    Ok(state)
}

async fn compute_branch_state(snap: &RepoSnapshot, branch: &str) -> anyhow::Result<BranchState> {
    let local = snap.locals.get(branch);
    let is_current = snap.current_branch.as_deref() == Some(branch);
    let on_remote = snap.remotes.contains(branch);
    let reference = if local.is_some() { branch.to_string() } else { format!("{}/{branch}", snap.remote()) };
    let p = Path::new(&snap.path);
    let (mut ahead, mut behind) = (0, 0);
    if let Some(base) = &snap.base {
        let counts = git(p, &["rev-list", "--left-right", "--count", &format!("{base}...{reference}")], 20_000).await?;
        let nums: Vec<i64> = counts.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        behind = nums.first().copied().unwrap_or(0);
        ahead = nums.get(1).copied().unwrap_or(0);
    }
    let mut unpushed = None;
    if on_remote && local.is_some() {
        let out = git(p, &["rev-list", "--count", &format!("{}/{branch}..{branch}", snap.remote())], 20_000).await?;
        unpushed = out.trim().parse().ok();
    }
    let merged_by_message = snap.merge_subjects.iter().any(|s| s.contains(branch));
    // «Влита» — только если у ветки были свои коммиты и они попали в базу. Ветка, только что
    // созданная от базы (её вершина лежит на первой линии базы), без коммитов — пустая, а не влитая.
    // Upstream считается, только если он указывает на одноимённую ветку: `git checkout -b x
    // origin/develop` сам ставит upstream origin/develop, и это не значит, что x где-то опубликована.
    let tracks_self = local.is_some_and(|l| l.upstream.as_deref() == Some(format!("{}/{branch}", snap.remote()).as_str()));
    let fresh = ahead == 0 && match &snap.base {
        Some(base) => tip_on_first_parent(p, base, &reference).await,
        None => false,
    };
    let merged = merged_by_message || (ahead == 0 && !fresh && (on_remote || tracks_self));
    Ok(BranchState {
        repo: snap.name.clone(),
        branch: branch.to_string(),
        base: snap.base.clone().unwrap_or_else(|| "—".into()),
        is_current,
        ahead,
        behind,
        dirty: if is_current { snap.dirty_files.len() as i64 } else { 0 },
        on_remote,
        unpushed,
        merged,
        last_commit: local.map(|l| CommitInfo { hash: l.hash.clone(), subject: l.subject.clone(), date: l.date.clone() }),
    })
}

/// Лежит ли вершина `reference` на первой линии истории `base` (ветку создали от базы и ничего
/// в ней не делали; влитые через merge-коммит ветки сюда не попадают).
async fn tip_on_first_parent(p: &Path, base: &str, reference: &str) -> bool {
    let Ok(tip) = git(p, &["rev-parse", reference], 20_000).await else { return false };
    let tip = tip.trim();
    match git(p, &["rev-list", "--first-parent", "--max-count=5000", base], 20_000).await {
        Ok(list) => list.lines().any(|l| l.trim() == tip),
        Err(_) => false,
    }
}

pub async fn branch_commits(snap: &RepoSnapshot, branch: &str) -> anyhow::Result<Vec<CommitInfo>> {
    let Some(base) = &snap.base else { return Ok(vec![]) };
    let reference = if snap.locals.contains_key(branch) { branch.to_string() } else { format!("{}/{branch}", snap.remote()) };
    let out = git(
        Path::new(&snap.path),
        &["log", "--format=%h%x00%s%x00%cI", "-n", "30", &format!("{base}..{reference}")],
        20_000,
    )
    .await?;
    Ok(out
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(|l| {
            let mut it = l.split('\0');
            CommitInfo {
                hash: it.next().unwrap_or("").into(),
                subject: it.next().unwrap_or("").into(),
                date: it.next().unwrap_or("").into(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_ids() {
        assert_eq!(task_id_from_branch("feat/12345-preset-model-icon"), Some(12345));
        assert_eq!(task_id_from_branch("12345"), Some(12345));
        assert_eq!(task_id_from_branch("fix/abc"), None);
        assert_eq!(task_id_from_branch("v1234567"), None);
    }

    #[test]
    fn web_urls() {
        assert_eq!(web_url_of(Some("git@github.com:a/b.git")).as_deref(), Some("https://github.com/a/b"));
        assert_eq!(web_url_of(Some("https://u:p@gitlab.com/a/b.git")).as_deref(), Some("https://gitlab.com/a/b"));
        assert_eq!(web_url_of(None), None);
    }

    #[test]
    fn refs_and_track() {
        let out = "refs/heads/main\0abc\0origin/main\0ahead 2, behind 1\0d\0s\nrefs/remotes/origin/HEAD\0\0\0\0\0\nrefs/remotes/origin/dev\0x\0\0\0d\0s\n";
        let (locals, remotes) = parse_refs(out, "origin");
        assert_eq!(locals["main"].upstream.as_deref(), Some("origin/main"));
        assert!(remotes.contains("dev") && !remotes.contains("HEAD"));
        assert_eq!(parse_track("ahead 2, behind 1"), (2, 1));
    }

    #[tokio::test]
    async fn scans_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("r");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| {
            desk_claude::command::std_command("git").args(args).current_dir(&repo).output().unwrap();
        };
        g(&["init", "-q", "-b", "main"]);
        g(&["-c", "user.email=a@b", "-c", "user.name=a", "commit", "-q", "--allow-empty", "-m", "init"]);
        std::fs::write(repo.join("f.txt"), "x").unwrap();
        let svc = GitService::new(&tmp.path().to_string_lossy(), &[]);
        assert_eq!(svc.list_repo_names().unwrap(), vec!["r".to_string()]);
        let snaps = svc.scan_all(false).await.unwrap();
        let s = &snaps[0];
        assert_eq!(s.current_branch.as_deref(), Some("main"));
        assert_eq!(s.dirty_files, vec!["f.txt".to_string()]);
        assert!(s.error.is_none());
        let b = branch_state(s, "main").await.unwrap();
        assert!(b.is_current && b.dirty == 1 && b.base == "—");
    }

    /// Пустая ветка от базы с upstream на базу (`checkout -b x origin/main`) — не «влита»;
    /// ветка со своими коммитами, влитая merge-коммитом, — «влита».
    #[tokio::test]
    async fn fresh_branch_is_not_merged() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let repos = tmp.path().join("repos");
        std::fs::create_dir_all(&repos).unwrap();
        let run = |dir: &std::path::Path, args: &[&str]| {
            let out = desk_claude::command::std_command("git")
                .args(["-c", "user.email=a@b", "-c", "user.name=a", "-c", "init.defaultBranch=main"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(tmp.path(), &["init", "-q", "--bare", origin.to_str().unwrap()]);
        run(&repos, &["clone", "-q", origin.to_str().unwrap(), "r"]);
        let r = repos.join("r");
        run(&r, &["commit", "-q", "--allow-empty", "-m", "init"]);
        run(&r, &["push", "-q", "origin", "HEAD:main"]);
        run(&r, &["fetch", "-q", "origin"]);
        // пустая: создана от origin/main, upstream — origin/main
        run(&r, &["branch", "--track", "feat/1-empty", "origin/main"]);
        // своя работа, влитая merge-коммитом и опубликованная
        run(&r, &["checkout", "-q", "-b", "feat/2-done"]);
        run(&r, &["commit", "-q", "--allow-empty", "-m", "work"]);
        run(&r, &["push", "-q", "-u", "origin", "feat/2-done"]);
        run(&r, &["checkout", "-q", "main"]);
        run(&r, &["merge", "-q", "--no-ff", "-m", "Слияние", "feat/2-done"]);
        run(&r, &["push", "-q", "origin", "main"]);
        run(&r, &["fetch", "-q", "origin"]);
        let svc = GitService::new(&repos.to_string_lossy(), &[]);
        let snaps = svc.scan_all(false).await.unwrap();
        let s = snaps.iter().find(|s| s.name == "r").unwrap();
        assert!(s.base.is_some(), "база: {:?}", s.base);
        let empty = branch_state(s, "feat/1-empty").await.unwrap();
        assert_eq!(empty.ahead, 0);
        assert!(!empty.merged, "пустая ветка не влита: {empty:?}");
        let done = branch_state(s, "feat/2-done").await.unwrap();
        assert!(done.merged, "влитая ветка: {done:?}");
    }

    fn sh(dir: &std::path::Path, args: &[&str]) -> String {
        let out = desk_claude::command::std_command("git")
            .args(["-c", "user.email=a@b", "-c", "user.name=a", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Репозиторий `r` в `root` с одним коммитом на `main`.
    fn repo_in(root: &std::path::Path) -> std::path::PathBuf {
        let r = root.join("r");
        std::fs::create_dir_all(&r).unwrap();
        sh(&r, &["init", "-q", "-b", "main"]);
        sh(&r, &["commit", "-q", "--allow-empty", "-m", "init"]);
        r
    }

    fn bare(root: &std::path::Path, name: &str) -> String {
        let p = root.join(name);
        sh(root, &["init", "-q", "--bare", p.to_str().unwrap()]);
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn remote_from_upstream_takes_longest_match() {
        assert_eq!(remote_of_upstream("main/main", &["origin", "main"]), Some("main"));
        assert_eq!(remote_of_upstream("team/x/dev", &["team", "team/x"]), Some("team/x"));
        assert_eq!(remote_of_upstream("main", &["main"]), None, "upstream — локальная ветка");
        assert_eq!(remote_of_upstream("mainline/main", &["main"]), None);
    }

    /// Удалённый `main` (upstream базы `main/main`) и ещё `origin`: статус (get-url, база) и fetch — в `main`.
    #[tokio::test]
    async fn remote_named_main_wins_by_upstream() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repos");
        std::fs::create_dir_all(&root).unwrap();
        let r = repo_in(&root);
        let main_url = bare(tmp.path(), "main.git");
        let other_url = bare(tmp.path(), "other.git");
        sh(&r, &["remote", "add", "main", &main_url]);
        sh(&r, &["push", "-q", "-u", "main", "main"]);
        sh(&r, &["remote", "add", "origin", &other_url]);
        assert_eq!(remote_name(&r, Some("main")).await, "main");
        assert_eq!(remote_name(&r, None).await, "main");
        let svc = GitService::new(&root.to_string_lossy(), &[]);
        let snaps = svc.scan_all(true).await.unwrap();
        let s = &snaps[0];
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!((s.remote(), s.remote_url.as_deref(), s.base.as_deref()), ("main", Some(main_url.as_str()), Some("main/main")));
        assert!(s.remotes.contains("main"));
        // Новый коммит в `main.git` из другого клона: fetch идёт в `main`, а не в `origin`.
        let other = tmp.path().join("other");
        sh(tmp.path(), &["clone", "-q", &main_url, other.to_str().unwrap()]);
        sh(&other, &["commit", "-q", "--allow-empty", "-m", "next"]);
        sh(&other, &["push", "-q", "origin", "main"]);
        let fetched = svc.fetch_all().await.unwrap();
        assert!(fetched.iter().all(|f| f.ok), "{fetched:?}");
        assert_eq!(sh(&r, &["rev-parse", "main/main"]), sh(&other, &["rev-parse", "HEAD"]));
    }

    /// Один remote без upstream — он; несколько без upstream — `origin`.
    #[tokio::test]
    async fn single_remote_without_upstream_else_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let r = repo_in(tmp.path());
        assert_eq!(remote_name(&r, Some("main")).await, "origin", "без remote — как раньше");
        let up = bare(tmp.path(), "up.git");
        sh(&r, &["remote", "add", "up", &up]);
        assert_eq!(remote_name(&r, Some("main")).await, "up");
        assert_eq!(remote_name(&r, None).await, "up");
        sh(&r, &["remote", "add", "origin", &bare(tmp.path(), "o.git")]);
        assert_eq!(remote_name(&r, Some("main")).await, "origin");
        assert_eq!(remote_name(&r, None).await, "origin");
    }
}
