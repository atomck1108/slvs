use super::*;

// ---------- файлы-источники ----------

const TOP_FILES: [&str; 22] = [
    "commitlint.config.js",
    "commitlint.config.cjs",
    "commitlint.config.mjs",
    "commitlint.config.ts",
    ".commitlintrc",
    ".commitlintrc.json",
    ".commitlintrc.yml",
    ".commitlintrc.yaml",
    ".commitlintrc.js",
    ".commitlintrc.cjs",
    "package.json",
    ".husky/commit-msg",
    ".githooks/commit-msg",
    ".gitmessage",
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    ".cursorrules",
    "CONTRIBUTING.md",
    ".github/CONTRIBUTING.md",
];
const RULE_DIRS: [&str; 4] = [".claude/skills", ".claude/commands", ".cursor/rules", ".gitlab/merge_request_templates"];

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        if p.is_dir() {
            if depth > 0 {
                walk(&p, depth - 1, out);
            }
        } else if p.extension().is_some_and(|e| matches!(e.to_str(), Some("md" | "mdc" | "txt"))) {
            out.push(p);
        }
    }
}

fn too_big(p: &Path) -> bool {
    p.metadata().map(|m| m.len()).unwrap_or(0) > MAX_FILE
}

/// Файлы правил репозитория (относительные пути, по порядку важности для поиска).
pub fn rule_files(repo: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in TOP_FILES {
        let p = repo.join(f);
        if !p.is_file() || too_big(&p) {
            continue;
        }
        // package.json — только если в нём настройка commitlint.
        if f == "package.json" && !std::fs::read_to_string(&p).unwrap_or_default().contains("commitlint") {
            continue;
        }
        out.push(f.to_string());
    }
    for d in RULE_DIRS {
        let mut found = Vec::new();
        walk(&repo.join(d), 3, &mut found);
        out.extend(found.into_iter().filter(|p| !too_big(p)).filter_map(|p| p.strip_prefix(repo).ok().map(|r| r.to_string_lossy().into_owned())));
    }
    // Порядок: машинные правила, шаблоны, скиллы и команды о коммитах, затем тексты.
    out.sort_by_key(|f| order(f));
    out
}

fn order(f: &str) -> u8 {
    let lower = f.to_lowercase();
    if lower.contains("commitlint") || f == "package.json" {
        0
    } else if lower.contains("commit-msg") {
        1
    } else if f == ".gitmessage" {
        2
    } else if lower.contains("pull_request_template") || lower.contains("merge_request_templates") {
        3
    } else if (f.starts_with(".claude/") || f.starts_with(".cursor/")) && is_rules_name(&lower) {
        4
    } else if f.starts_with(".claude/") || f.starts_with(".cursor/") {
        6
    } else {
        5
    }
}

pub(super) fn is_rules_name(s: &str) -> bool {
    let s = s.to_lowercase();
    ["commit", "коммит", "branch", "ветк", "pull-request", "pull_request", "merge-request", "/pr", "pr-", "-pr", "git"].iter().any(|w| s.contains(w))
}

/// Отпечаток файлов правил: (путь, хеш, строк) по каждому.
pub fn fingerprint(repo: &Path) -> Vec<(String, String, usize)> {
    use sha2::Digest;
    rule_files(repo)
        .into_iter()
        .filter_map(|f| {
            let text = std::fs::read(repo.join(&f)).ok()?;
            let hash = hex::encode(sha2::Sha256::digest(&text))[..16].to_string();
            let lines = String::from_utf8_lossy(&text).lines().count();
            Some((f, hash, lines))
        })
        .collect()
}

pub fn signature(fp: &[(String, String, usize)]) -> String {
    use sha2::Digest;
    let joined: String = fp.iter().map(|(f, h, _)| format!("{f}\t{h}\n")).collect();
    hex::encode(sha2::Sha256::digest(joined.as_bytes()))[..16].to_string()
}

fn cache() -> &'static Mutex<HashMap<PathBuf, (String, Discovered)>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, (String, Discovered)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Правила, найденные в репозитории: пересчёт, когда файлы правил поменялись (или `rescan`).
pub fn discover(repo: &Path, rescan: bool) -> Discovered {
    let sig = signature(&fingerprint(repo));
    if !rescan {
        if let Some((s, d)) = cache().lock().unwrap().get(repo) {
            if *s == sig {
                return d.clone();
            }
        }
    }
    let d = scan_repo(repo);
    cache().lock().unwrap().insert(repo.to_path_buf(), (sig, d.clone()));
    d
}
