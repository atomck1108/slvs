use std::path::Path;

use super::index::{RepoIndex, Shared};
use super::parse::clip_chars;
use super::*;

// ---------- запросы ----------

/// Корень запроса: имя (для вывода путей при нескольких корнях) и индекс.
pub struct Root {
    pub name: String,
    pub index: Shared,
}

fn split_query(q: &str) -> (Option<&str>, &str) {
    let q = q.trim().trim_end_matches("()");
    if let Some((a, b)) = q.rsplit_once("::").or_else(|| q.rsplit_once('.')).or_else(|| q.rsplit_once('#')) {
        if !a.is_empty() && !b.is_empty() {
            return (Some(a.rsplit("::").next().unwrap_or(a).rsplit('.').next().unwrap_or(a)), b);
        }
    }
    (None, q)
}

/// Имя модуля файла: `board/permits.rs` → `permits`, `board/mod.rs` → `board`.
pub(super) fn module_of(file: &str) -> Vec<&str> {
    let mut parts = file.rsplit('/');
    let stem = parts.next().unwrap_or("").split('.').next().unwrap_or("");
    let dir = parts.next().unwrap_or("");
    if matches!(stem, "mod" | "index" | "lib" | "__init__") { vec![dir] } else { vec![stem, dir] }
}

pub(super) fn is_test_path(p: &str) -> bool {
    p.contains("test") || p.contains("/tests/") || p.contains(".spec.")
}

#[derive(Clone)]
pub(super) struct Hit {
    pub(super) root: usize,
    pub(super) file: String,
    pub(super) sym: Sym,
    pub(super) rank: u8,
}

pub(super) fn find(roots: &[(&str, &RepoIndex)], query: &str, kind: Option<&str>) -> Vec<Hit> {
    let (parent, name) = split_query(query);
    let lname = name.to_lowercase();
    let mut hits = vec![];
    for (ri, (_, idx)) in roots.iter().enumerate() {
        for (file, s) in idx.iter() {
            if kind.is_some_and(|k| k != s.kind) {
                continue;
            }
            // `Тип::метод` или `модуль::функция` (модуль — имя файла или папки).
            let rank = if s.name == name {
                0
            } else {
                let low = s.name.to_lowercase();
                if low == lname {
                    1
                } else if lname.len() >= 3 && low.starts_with(&lname) {
                    2
                } else if lname.len() >= 3 && low.contains(&lname) {
                    3
                } else {
                    continue;
                }
            };
            let pmatch = parent.is_none_or(|p| s.parent.as_deref().is_some_and(|sp| sp.eq_ignore_ascii_case(p)) || module_of(file).iter().any(|m| m.eq_ignore_ascii_case(p)));
            if !pmatch {
                continue;
            }
            hits.push(Hit { root: ri, file: file.to_string(), sym: s.clone(), rank });
        }
    }
    // Точнее выше; среди равных — не тесты, определения с телом, короче имя.
    hits.sort_by(|a, b| hit_key(a).cmp(&hit_key(b)));
    hits
}

fn hit_key(h: &Hit) -> (u8, bool, bool, usize, &str, u32) {
    (h.rank, is_test_path(&h.file), h.sym.end == h.sym.line, h.sym.name.len(), &h.file, h.sym.line)
}

pub(super) fn loc(roots: &[(&str, &RepoIndex)], h: &Hit) -> String {
    let prefix = if roots.len() > 1 { format!("{}:", roots[h.root].0) } else { String::new() };
    if h.sym.end > h.sym.line {
        format!("{prefix}{}:{}-{}", h.file, h.sym.line, h.sym.end)
    } else {
        format!("{prefix}{}:{}", h.file, h.sym.line)
    }
}

pub(super) fn header(roots: &[(&str, &RepoIndex)]) -> String {
    if roots.len() == 1 {
        format!("(пути от {})\n", roots[0].1.root.display())
    } else {
        format!("(пути: {})\n", roots.iter().map(|(n, i)| format!("{n}: = {}", i.root.display())).collect::<Vec<_>>().join("; "))
    }
}

pub(super) fn with_locked<T>(roots: &[Root], f: impl FnOnce(&[(&str, &RepoIndex)]) -> T) -> T {
    let guards: Vec<_> = roots.iter().map(|r| (r.name.as_str(), r.index.lock().unwrap_or_else(|e| e.into_inner()))).collect();
    let view: Vec<(&str, &RepoIndex)> = guards.iter().map(|(n, g)| (*n, &**g)).collect();
    f(&view)
}

/// `find_symbol`: где определено.
pub fn find_symbol(roots: &[Root], query: &str, kind: Option<&str>, limit: usize) -> String {
    with_locked(roots, |rs| {
        let hits = find(rs, query, kind);
        if hits.is_empty() {
            return format!("«{query}» в индексе не найден. Попробуй часть имени или Grep.");
        }
        let mut out = header(rs);
        for h in hits.iter().take(limit) {
            let parent = h.sym.parent.as_deref().map(|p| format!(" [{p}]")).unwrap_or_default();
            out.push_str(&format!("{} {}{} — {}\n  {}\n", h.sym.kind, h.sym.name, parent, loc(rs, h), h.sym.sig));
        }
        if hits.len() > limit {
            out.push_str(&format!("… ещё {} (уточни запрос или kind)\n", hits.len() - limit));
        }
        out
    })
}

/// `file_outline`: оглавление файла.
pub fn file_outline(roots: &[Root], path: &str) -> String {
    with_locked(roots, |rs| {
        let path = path.trim();
        for (name, idx) in rs {
            let rel = Path::new(path).strip_prefix(&idx.root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.trim_start_matches("./").to_string());
            let rel = rel.strip_prefix(&format!("{name}:")).unwrap_or(&rel).to_string();
            let Some(f) = idx.file(&rel) else { continue };
            let mut out = format!("{rel} ({} символов, {} КБ)\n", f.syms.len(), f.bytes.div_ceil(1024));
            for s in &f.syms {
                let pad = if s.parent.is_some() { "  " } else { "" };
                out.push_str(&format!("{pad}{}-{} {} {}\n", s.line, s.end, s.kind, clip_chars(&s.sig, 140)));
            }
            return out;
        }
        format!("Файла {path} нет в индексе (не исходник, больше 512 КБ или вне репозитория).")
    })
}
