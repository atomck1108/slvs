use std::path::Path;

use super::fsutil::{copy_capped, dir_size, size_of};
use super::plan::skip_dir;

pub(super) const SEEDED: &str = ".slvs-seeded";

/// Имена пакетов (`[package] name`) в `Cargo.toml` папки и вложенных (до `depth` уровней).
pub(super) fn cargo_packages(dir: &Path, depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(toml) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        let mut in_package = false;
        for l in toml.lines().map(str::trim) {
            if l.starts_with('[') {
                in_package = l == "[package]";
            } else if let Some(v) = l.strip_prefix("name").map(str::trim_start).and_then(|v| v.strip_prefix('=')).filter(|_| in_package) {
                out.push(v.trim().trim_matches(['"', '\'']).to_string());
                break;
            }
        }
    }
    if depth == 0 {
        return out;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_dir()) && !skip_dir(&n) {
            out.extend(cargo_packages(&e.path(), depth - 1));
        }
    }
    out
}

/// `<пакет>-<хэш>`: хэш единицы сборки (16 шестнадцатеричных знаков) или `None`.
fn unit_hash<'a>(name: &'a str, pkg: &str) -> Option<&'a str> {
    name.strip_prefix(pkg)?.strip_prefix('-').filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Убрать из засеянного профиля (`target/debug`) сборки пакетов `local`: тесты и бинари с путями
/// исходного каталога (`env!("CARGO_BIN_EXE_…")` указывал бы в target другой задачи, а после его
/// удаления — в никуда). Cargo пересоберёт их сам. Раскладки cargo: новая (`build/<пакет>/<хэш>/`)
/// и прежняя (`.fingerprint/<пакет>-<хэш>`, `deps/*-<хэш>*`, `build/<пакет>-<хэш>`). Возвращает число убранных единиц.
pub fn drop_local_units(debug: &Path, local: &[String]) -> usize {
    let mut n = 0;
    let names = |d: &Path| -> Vec<String> { std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect() };
    for pkg in local {
        let new_layout = debug.join("build").join(pkg);
        if new_layout.is_dir() {
            n += names(&new_layout).len();
            let _ = std::fs::remove_dir_all(&new_layout);
        }
        let mut tags = Vec::new();
        for f in names(&debug.join(".fingerprint")) {
            if let Some(h) = unit_hash(&f, pkg) {
                tags.push(format!("-{h}"));
                let _ = std::fs::remove_dir_all(debug.join(".fingerprint").join(&f));
                n += 1;
            }
        }
        for b in names(&debug.join("build")) {
            if unit_hash(&b, pkg).is_some() {
                let _ = std::fs::remove_dir_all(debug.join("build").join(&b));
            }
        }
        if !tags.is_empty() {
            for f in names(&debug.join("deps")) {
                if tags.iter().any(|t| f.contains(t.as_str())) {
                    let _ = std::fs::remove_file(debug.join("deps").join(&f));
                }
            }
        }
    }
    n
}
/// Засеять target задачи из `src`: профиль `debug` без `incremental`, служебные файлы корня.
pub(super) async fn seed_target(src: &Path, dst: &Path, budget: u64, local: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    let _ = std::fs::create_dir_all(dst.join("debug"));
    for f in ["CACHEDIR.TAG", ".rustc_info.json"] {
        let _ = std::fs::copy(src.join(f), dst.join(f));
    }
    let mut left = budget;
    let mut entries: Vec<_> = std::fs::read_dir(src.join("debug")).map(|rd| rd.flatten().collect()).unwrap_or_default();
    entries.sort_by_key(|e| e.file_name());
    let t = std::time::Instant::now();
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "incremental" || name == ".cargo-lock" {
            continue;
        }
        let to = dst.join("debug").join(&name);
        if to.exists() {
            continue;
        }
        let note = copy_capped(&e.path(), &to, left).await;
        if note.contains("не скопировано") || note.contains("не удалась") {
            notes.push(note);
        }
        left = left.saturating_sub(size_of(to).await);
    }
    let (debug, local) = (dst.join("debug"), local.to_vec());
    let dropped = tokio::task::spawn_blocking(move || drop_local_units(&debug, &local)).await.unwrap_or(0);
    if dropped > 0 {
        notes.push(format!("Rust: из копии убрано сборок крейтов репозитория — {dropped} (cargo пересоберёт с путями этой задачи)"));
    }
    let _ = std::fs::write(dst.join(SEEDED), src.to_string_lossy().as_bytes());
    notes.push(format!("Rust: target задачи засеян из {} за {:.1} с", src.display(), t.elapsed().as_secs_f64()));
    notes
}

/// Убрать target задачи; `true` — было что убрать.
pub fn drop_target(target: &Path) -> bool {
    if !target.exists() {
        return false;
    }
    let size = dir_size(target);
    match std::fs::remove_dir_all(target) {
        Ok(()) => {
            tracing::info!("кэш сборки: убран {} ({} МБ) — задача остановлена", target.display(), size >> 20);
            true
        }
        Err(e) => {
            tracing::warn!("кэш сборки: не убран {}: {e}", target.display());
            false
        }
    }
}
