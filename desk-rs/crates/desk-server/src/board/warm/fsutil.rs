use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub(super) fn mtime(p: &Path) -> SystemTime {
    std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Размер папки (ссылки не раскрываются).
pub fn dir_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0)
}

fn first_file(p: &Path, depth: usize) -> Option<PathBuf> {
    let mut rd: Vec<_> = std::fs::read_dir(p).ok()?.flatten().collect();
    rd.sort_by_key(|e| e.file_name());
    for e in &rd {
        if e.file_type().is_ok_and(|t| t.is_file()) {
            return Some(e.path());
        }
    }
    if depth == 0 {
        return None;
    }
    rd.iter().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).find_map(|e| first_file(&e.path(), depth - 1))
}

/// Копия из `src` в папку `dst_dir` будет reflink (без места на диске)?
pub(super) async fn reflink_ok(src: &Path, dst_dir: &Path) -> bool {
    let Some(f) = first_file(src, 3) else { return false };
    let _ = std::fs::create_dir_all(dst_dir);
    let probe = dst_dir.join(".slvs-reflink-probe");
    let ok = super::gitops::run("cp", dst_dir, &["--reflink=always", &f.to_string_lossy(), &probe.to_string_lossy()], Duration::from_secs(20)).await.is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

pub(super) async fn size_of(p: PathBuf) -> u64 {
    tokio::task::spawn_blocking(move || dir_size(&p)).await.unwrap_or(u64::MAX)
}

/// `cp -a --reflink=auto`; без reflink — только если влезает в `budget`. Возвращает заметку.
pub(super) async fn copy_capped(src: &Path, dst: &Path, budget: u64) -> String {
    let parent = dst.parent().unwrap_or(dst).to_path_buf();
    let _ = std::fs::create_dir_all(&parent);
    let reflink = reflink_ok(src, &parent).await;
    if !reflink {
        let size = size_of(src.to_path_buf()).await;
        if size > budget {
            return format!("{}: не скопировано — {} МБ без reflink больше предела кэша ({} МБ)", dst.display(), size >> 20, budget >> 20);
        }
    }
    let t = std::time::Instant::now();
    let (s, d) = (src.to_string_lossy().into_owned(), dst.to_string_lossy().into_owned());
    match super::gitops::run("cp", &parent, &["-a", "--reflink=auto", &s, &d], Duration::from_secs(900)).await {
        Ok(_) => format!("{d}: скопировано{} за {:.1} с", if reflink { " (reflink)" } else { "" }, t.elapsed().as_secs_f64()),
        Err(e) => {
            let _ = std::fs::remove_dir_all(dst);
            format!("{d}: копия не удалась: {e:#}")
        }
    }
}
pub(super) async fn ignored(wt: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(wt).unwrap_or(path).to_string_lossy().into_owned();
    super::gitops::git(wt, &["check-ignore", "-q", &rel]).await.is_ok()
}

/// Умеет ли файловая система папки reflink: `cp --reflink=always` пробного файла (`cp` — программа,
/// в тестах подделка). `None` — проверить не удалось (папки нет и не создать).
pub fn reflink_supported(cp: &str, dir: &Path) -> Option<bool> {
    std::fs::create_dir_all(dir).ok()?;
    let src = dir.join(format!(".slvs-reflink-src-{}", std::process::id()));
    let dst = dir.join(format!(".slvs-reflink-dst-{}", std::process::id()));
    std::fs::write(&src, b"reflink probe").ok()?;
    let ok = desk_claude::command::std_command(cp).arg("--reflink=always").arg(&src).arg(&dst).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&dst);
    Some(ok)
}
