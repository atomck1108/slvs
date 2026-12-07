//! Коммит исходников — в `SLVS_COMMIT` (обновление из клона сравнивает его с origin).
//! Версия — в `SLVS_VERSION` (см. [`version`]): только показывается, обновление на неё не смотрит.
//! Вариант сборки: `cfg(slvs_private)`, если есть `src/private` и не задан `SLVS_PUBLIC=1` (см. `src/ext.rs`).

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

/// Путь из `git rev-parse --git-path` (в worktree `refs/tags` и `packed-refs` — в общем каталоге).
fn git_path(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(git(&["rev-parse", "--git-path", path])?);
    Some(if p.is_absolute() { p } else { std::env::current_dir().unwrap_or_default().join(p) })
}

/// Следить можно только за существующим путём: несуществующий cargo считает изменённым всегда.
fn rerun_if_exists(p: &Path) {
    if p.exists() {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}

fn main() {
    variant();
    version();
    if let Some(sha) = git(&["rev-parse", "HEAD"]) {
        println!("cargo:rustc-env=SLVS_COMMIT={sha}");
    }
    // Пересборка при смене коммита: HEAD и его журнал меняются при pull, checkout, commit.
    for path in ["HEAD", "logs/HEAD"] {
        if let Some(p) = git_path(path) {
            rerun_if_exists(&p);
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}

/// Версия S.L.V.S. — из тегов `vX.Y.Z`, `Cargo.toml` не поднимается. По порядку:
/// 1. `desk-rs/VERSION` — его пишет pack.sh / pack-linux.sh в архив (там нет `.git` с тегами);
/// 2. `git describe` от последнего тега `v*` на этой ветке (`0.1.5`, после тега — `0.1.5-3-gabc1234`);
/// 3. старший тег `vX.Y.Z` в репозитории (тег пока не на этой ветке);
/// 4. версия из `Cargo.toml`.
///
/// Пересборка — при смене тегов (`packed-refs`, `refs/tags`) или файла; коммит и так пересобирает
/// desk-server (`SLVS_COMMIT`), так что хвост `-N-gsha` лишних пересборок не добавляет.
fn version() {
    let file = Path::new("../../VERSION");
    rerun_if_exists(file);
    let from_file = std::fs::read_to_string(file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let v = from_file.or_else(|| {
        // Теги — только этого репозитория: архив, распакованный внутри чужого git-репозитория, его теги не берёт.
        if git(&["rev-parse", "--show-prefix"]).as_deref() != Some("desk-rs/crates/desk-server/") {
            return None;
        }
        for path in ["packed-refs", "refs/tags"] {
            if let Some(p) = git_path(path) {
                rerun_if_exists(&p);
            }
        }
        git(&["describe", "--tags", "--match", "v[0-9]*"])
            .or_else(|| highest_tag(&git(&["tag", "-l", "v[0-9]*"])?))
            .map(|t| t.trim_start_matches('v').to_string())
    });
    println!("cargo:rustc-env=SLVS_VERSION={}", v.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()));
}

/// Старший тег `vX.Y.Z` (без меток вроде `-test`) по номеру, а не по строке: `v0.1.10` > `v0.1.9`.
fn highest_tag(tags: &str) -> Option<String> {
    tags.lines()
        .filter_map(|t| {
            let mut n = t.trim().strip_prefix('v')?.split('.').map(|p| p.parse::<u64>().ok());
            let v = (n.next()??, n.next()??, n.next()??);
            n.next().is_none().then_some((v, t.trim().to_string()))
        })
        .max()
        .map(|(_, t)| t)
}

/// Приватные функции владельца (`src/private`) в публичный архив не входят: без них — публичный набор `src/ext.rs`.
fn variant() {
    println!("cargo::rustc-check-cfg=cfg(slvs_private)");
    println!("cargo:rerun-if-env-changed=SLVS_PUBLIC");
    let private = Path::new("src/private");
    println!("cargo:rerun-if-changed={}", if private.exists() { "src/private" } else { "src" });
    if private.exists() && std::env::var("SLVS_PUBLIC").map_or(true, |v| v != "1") {
        println!("cargo:rustc-cfg=slvs_private");
    }
}
