use std::path::{Path, PathBuf};

use super::fsutil::{copy_capped, ignored, reflink_ok, size_of};
use super::settings::WarmSettings;

/// `node_modules` основного дерева для worktree.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeUnit {
    pub src: PathBuf,
    pub dst: PathBuf,
    /// Папка пакета в основном дереве и в worktree (там lock-файл).
    pub repo_dir: PathBuf,
    pub wt_dir: PathBuf,
}

/// Как получить `node_modules` в worktree.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeWay {
    /// Копия из основного дерева (с reflink — почти мгновенно).
    Copy,
    /// Установка из общего кэша без сети: `программа аргументы…`.
    Install(Vec<String>),
    /// Ничего: копия не влезает, а установка не годится (lock-файл другой).
    Skip,
}

/// Команда установки из кэша по lock-файлу пакета.
pub fn offline_install(dir: &Path) -> Option<Vec<String>> {
    let cmd: &[&str] = if dir.join("pnpm-lock.yaml").exists() {
        &["pnpm", "install", "--prefer-offline", "--frozen-lockfile"]
    } else if dir.join("yarn.lock").exists() {
        &["yarn", "install", "--prefer-offline", "--frozen-lockfile", "--non-interactive"]
    } else if dir.join("package-lock.json").exists() {
        &["npm", "ci", "--prefer-offline", "--no-audit", "--no-fund"]
    } else if dir.join("bun.lock").exists() || dir.join("bun.lockb").exists() {
        &["bun", "install", "--frozen-lockfile"]
    } else {
        return None;
    };
    Some(cmd.iter().map(|s| s.to_string()).collect())
}

/// Выбор пути (замер на ext4 без reflink, `workspaCE`, 816 МБ, yarn 1, кэш тёплый: копия 6,3–7,6 с против
/// 9,8–10,7 с установки при горячем кэше страниц, 33 с против 41 с при холодном, холодная установка
/// с пустым кэшем — 63 с). Поэтому копия — всегда, когда влезает; установка из кэша — когда копия не
/// влезает в предел кэша, и у pnpm (его `node_modules` — жёсткие ссылки на общее хранилище: ни места, ни
/// копирования). Установка годится, только если lock-файл в worktree тот же, что в основном дереве.
pub fn node_way(reflink: bool, size: u64, budget: u64, install: Option<Vec<String>>, lock_same: bool) -> NodeWay {
    let install = install.filter(|_| lock_same);
    if reflink {
        return NodeWay::Copy;
    }
    match install {
        Some(cmd) if cmd[0] == "pnpm" || size > budget => NodeWay::Install(cmd),
        _ if size > budget => NodeWay::Skip,
        _ => NodeWay::Copy,
    }
}

pub(super) fn lock_same(n: &NodeUnit) -> bool {
    ["pnpm-lock.yaml", "yarn.lock", "package-lock.json", "bun.lock", "bun.lockb"].iter().any(|f| {
        let (a, b) = (std::fs::read(n.repo_dir.join(f)), std::fs::read(n.wt_dir.join(f)));
        matches!((a, b), (Ok(a), Ok(b)) if a == b)
    })
}

pub(super) async fn node_modules(n: &NodeUnit, wt: &Path, env: &[(String, String)], s: &WarmSettings) -> Vec<String> {
    if !ignored(wt, &n.dst).await {
        return vec![format!("{}: не скопировано — git не игнорирует эту папку", n.dst.display())];
    }
    let parent = n.dst.parent().unwrap_or(&n.dst).to_path_buf();
    let reflink = reflink_ok(&n.src, &parent).await;
    let size = if reflink { 0 } else { size_of(n.src.clone()).await };
    match node_way(reflink, size, s.copy_budget(), offline_install(&n.wt_dir), lock_same(n)) {
        NodeWay::Copy => vec![copy_capped(&n.src, &n.dst, s.copy_budget()).await],
        NodeWay::Skip => vec![format!("{}: не скопировано — {} МБ без reflink больше предела кэша, а lock-файл другой", n.dst.display(), size >> 20)],
        NodeWay::Install(cmd) => {
            let t = std::time::Instant::now();
            let mut c = desk_claude::command::tokio_command(&cmd[0]);
            c.args(&cmd[1..]).current_dir(&n.wt_dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true).envs(env.iter().map(|(k, v)| (k, v)));
            match tokio::time::timeout(s.prepare_timeout, c.output()).await {
                Ok(Ok(o)) if o.status.success() => vec![format!("{}: установлено из общего кэша ({}) за {:.1} с", n.dst.display(), cmd.join(" "), t.elapsed().as_secs_f64())],
                r => {
                    let why = match r {
                        Ok(Ok(o)) => format!("код {}", o.status.code().unwrap_or(-1)),
                        Ok(Err(e)) => e.to_string(),
                        Err(_) => "таймаут".into(),
                    };
                    vec![format!("{}: установка из кэша не удалась ({why}) — агент поставит сам", n.dst.display())]
                }
            }
        }
    }
}
