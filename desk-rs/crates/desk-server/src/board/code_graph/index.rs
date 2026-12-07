use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use serde::Serialize;

use super::parse::parse;
use super::*;

// ---------- индекс корня ----------

#[derive(Debug)]
pub struct FileIdx {
    pub syms: Vec<Sym>,
    pub bytes: u64,
}

pub(super) struct Entry {
    mtime: Option<SystemTime>,
    size: u64,
    pub(super) idx: Arc<FileIdx>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub built_at: String,
    pub files: usize,
    pub symbols: usize,
    /// Байт исходников в индексе.
    pub source_bytes: u64,
    /// Примерный размер самого индекса в памяти.
    pub index_bytes: u64,
    /// Сколько длилось последнее обновление и сколько файлов перечитано.
    pub ms: u64,
    pub reparsed: usize,
}

pub struct RepoIndex {
    pub root: PathBuf,
    pub(super) files: BTreeMap<String, Entry>,
    pub stats: Stats,
    used: Instant,
}

/// Файлы корня: отслеживаемые и новые неигнорируемые (`git ls-files -co --exclude-standard`).
fn list_files(root: &Path) -> anyhow::Result<Vec<String>> {
    let out = desk_claude::command::std_command("git").arg("-C").arg(root).args(["ls-files", "-co", "--exclude-standard", "-z"]).output()?;
    if !out.status.success() {
        anyhow::bail!("{} — не git-репозиторий: {}", root.display(), String::from_utf8_lossy(&out.stderr).trim());
    }
    let skip = ["node_modules/", "target/", "dist/", "vendor/", ".godot/", "build/", "third_party/"];
    let skip_inner = skip.map(|s| format!("/{s}"));
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty() && Lang::of(p).is_some())
        .filter(|p| !skip.iter().zip(&skip_inner).any(|(s, inner)| p.starts_with(s) || p.contains(inner.as_str())) && !p.ends_with(".min.js"))
        .take(MAX_FILES)
        .map(String::from)
        .collect())
}

impl RepoIndex {
    fn new(root: &Path) -> RepoIndex {
        RepoIndex { root: root.to_path_buf(), files: BTreeMap::new(), stats: Stats::default(), used: Instant::now() }
    }

    /// Перечитать изменившиеся файлы; `force` — все.
    pub fn refresh(&mut self, force: bool) -> anyhow::Result<()> {
        let t0 = Instant::now();
        let list = list_files(&self.root)?;
        let mut next = BTreeMap::new();
        let mut reparsed = 0;
        for rel in list {
            let path = self.root.join(&rel);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if !meta.is_file() || meta.len() > MAX_FILE {
                continue;
            }
            let mtime = meta.modified().ok();
            if !force {
                if let Some(e) = self.files.remove(&rel) {
                    if e.mtime == mtime && e.size == meta.len() {
                        next.insert(rel, e);
                        continue;
                    }
                }
            }
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            let lang = Lang::of(&rel).expect("отфильтровано по расширению");
            let idx = FileIdx { syms: parse(&src, lang), bytes: meta.len() };
            reparsed += 1;
            next.insert(rel, Entry { mtime, size: meta.len(), idx: Arc::new(idx) });
        }
        self.files = next;
        let symbols = self.files.values().map(|e| e.idx.syms.len()).sum();
        let index_bytes = self.files.iter().map(|(p, e)| p.len() as u64 + 48 + e.idx.syms.iter().map(|s| (s.name.len() + s.sig.len() + 64) as u64).sum::<u64>()).sum();
        self.stats = Stats {
            built_at: crate::util::iso_now(),
            files: self.files.len(),
            symbols,
            source_bytes: self.files.values().map(|e| e.idx.bytes).sum(),
            index_bytes,
            ms: t0.elapsed().as_millis() as u64,
            reparsed,
        };
        self.used = Instant::now();
        Ok(())
    }

    pub fn file(&self, rel: &str) -> Option<&FileIdx> {
        self.files.get(rel).map(|e| e.idx.as_ref())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Sym)> {
        self.files.iter().flat_map(|(p, e)| e.idx.syms.iter().map(move |s| (p.as_str(), s)))
    }
}

pub(super) type Shared = Arc<Mutex<RepoIndex>>;

fn cache() -> &'static Mutex<HashMap<PathBuf, Shared>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Shared>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Индекс корня, свежий на момент вызова (инкрементально). Вызывать из блокирующего потока.
pub fn index(root: &Path, force: bool) -> anyhow::Result<Shared> {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let shared = {
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        if !c.contains_key(&root) && c.len() >= MAX_ROOTS {
            let old = c.iter().filter_map(|(k, v)| v.try_lock().ok().map(|g| (k.clone(), g.used))).min_by_key(|(_, u)| *u).map(|(k, _)| k);
            if let Some(k) = old {
                c.remove(&k);
            }
        }
        c.entry(root.clone()).or_insert_with(|| Arc::new(Mutex::new(RepoIndex::new(&root)))).clone()
    };
    shared.lock().unwrap_or_else(|e| e.into_inner()).refresh(force)?;
    Ok(shared)
}

/// Снимок статистики корня, если он уже в памяти.
pub fn cached_stats(root: &Path) -> Option<Stats> {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let c = cache().lock().unwrap_or_else(|e| e.into_inner());
    let s = c.get(&root)?.lock().ok()?.stats.clone();
    Some(s)
}
