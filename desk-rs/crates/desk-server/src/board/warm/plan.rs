use std::path::{Path, PathBuf};

use super::fsutil::mtime;
use super::node::NodeUnit;
use super::settings::WarmSettings;
use super::target::cargo_packages;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rust,
    Node,
    Godot,
}

/// Что собирается в репозитории: вид и папка относительно корня (`""` — корень).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub kind: Kind,
    pub dir: PathBuf,
}

const SKIP_DIRS: [&str; 8] = ["node_modules", "target", "vendor", "build", "dist", "out", "bin", "obj"];

/// Папка не для обхода: скрытая или служебная (`target`, `node_modules`, …).
pub(super) fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || SKIP_DIRS.contains(&name)
}

/// Корень (`""`) и папки первого уровня репозитория (без скрытых и служебных), по порядку имён.
pub(super) fn top_dirs(repo: &Path) -> Vec<PathBuf> {
    let mut subs: Vec<PathBuf> = std::fs::read_dir(repo)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !skip_dir(n))
        .map(PathBuf::from)
        .collect();
    subs.sort();
    std::iter::once(PathBuf::new()).chain(subs).collect()
}

/// Виды сборки по файлам репозитория: корень и папки первого уровня.
pub fn detect(repo: &Path) -> Vec<Unit> {
    let dirs = top_dirs(repo);
    let root_cargo = repo.join("Cargo.toml").exists();
    let mut out = Vec::new();
    for d in dirs {
        let at = repo.join(&d);
        // Крейт внутри корневого workspace — та же сборка.
        if at.join("Cargo.toml").exists() && (d.as_os_str().is_empty() || !root_cargo) {
            out.push(Unit { kind: Kind::Rust, dir: d.clone() });
        }
        if at.join("package.json").exists() {
            out.push(Unit { kind: Kind::Node, dir: d.clone() });
        }
        if at.join("project.godot").exists() {
            out.push(Unit { kind: Kind::Godot, dir: d.clone() });
        }
    }
    out
}

/// Папка кэша репозитория проекта: `DATA_DIR/cache/<проект>/<репозиторий>`.
pub fn repo_cache(data_dir: &Path, pid: &str, repo_name: &str) -> PathBuf {
    data_dir.join("cache").join(crate::uploads::safe_segment(pid)).join(crate::uploads::safe_segment(repo_name))
}

/// Что сделать с новым worktree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// Окружение сессии агента.
    pub env: Vec<(String, String)>,
    /// Засеять target задачи: (откуда, куда).
    pub target_seed: Option<(PathBuf, PathBuf)>,
    /// Пакеты cargo самого репозитория: их сборки из засеянной копии убираются.
    pub local_crates: Vec<String>,
    /// Копии папок в worktree: (откуда, куда, только если git её игнорирует).
    pub copies: Vec<(PathBuf, PathBuf, bool)>,
    /// `node_modules` из основного дерева: копия или установка из общего кэша ([`node_way`]).
    pub node: Vec<NodeUnit>,
    pub notes: Vec<String>,
}

/// План прогрева (без побочных действий). `owner_target` — `CARGO_TARGET_DIR`, заданный владельцем в окружении:
/// тогда свой target задаче не назначается (решение владельца). `legacy` — `board.warmup.<проект>` из конфига.
pub fn plan(repo: &Path, wt: &Path, cache: &Path, s: &WarmSettings, owner_target: Option<&str>, legacy: Option<&super::Warmup>) -> Plan {
    let mut p = Plan::default();
    p.env.extend(legacy.into_iter().flat_map(|w| w.env.iter().cloned()));
    for dir in legacy.into_iter().flat_map(|w| &w.copy) {
        p.copies.push((repo.join(dir), wt.join(dir), false));
    }
    if !s.auto {
        return p;
    }
    let wt_name = wt.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for u in detect(repo) {
        match u.kind {
            Kind::Rust if p.target_seed.is_none() && !p.env.iter().any(|(k, _)| k == "CARGO_TARGET_DIR") => {
                if let Some(t) = owner_target.filter(|t| !t.trim().is_empty()) {
                    p.notes.push(format!("Rust: CARGO_TARGET_DIR задан владельцем ({t}) — остаётся"));
                    continue;
                }
                let dst = cache.join("tasks").join(&wt_name).join("target");
                let base = cache.join("base");
                let main = repo.join(&u.dir).join("target");
                let src = [main, base].into_iter().filter(|d| d.join("debug").is_dir()).max_by_key(|d| mtime(&d.join("debug")));
                p.env.push(("CARGO_TARGET_DIR".into(), dst.to_string_lossy().into_owned()));
                match src {
                    Some(src) => {
                        p.target_seed = Some((src, dst));
                        let mut names = cargo_packages(&repo.join(&u.dir), 4);
                        names.extend(cargo_packages(&wt.join(&u.dir), 4));
                        names.sort();
                        names.dedup();
                        p.local_crates = names;
                    }
                    None => p.notes.push("Rust: засеять нечем (нет target в основном дереве и базы) — первая сборка холодная".into()),
                }
            }
            Kind::Node => {
                let (src, dst) = (repo.join(&u.dir).join("node_modules"), wt.join(&u.dir).join("node_modules"));
                if src.is_dir() {
                    p.node.push(NodeUnit { src, dst, repo_dir: repo.join(&u.dir), wt_dir: wt.join(&u.dir) });
                }
            }
            Kind::Godot if legacy.is_none_or(|w| w.copy.is_empty()) => {
                let (src, dst) = (repo.join(&u.dir).join(".godot"), wt.join(&u.dir).join(".godot"));
                if src.is_dir() {
                    p.copies.push((src, dst, true));
                }
            }
            _ => {}
        }
    }
    p
}
