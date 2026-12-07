//! Скиллы проекта через куратора и окно «MCP»: `list_skills`, `add_skill`, `update_skill`, `remove_skill`.
//!
//! Источник — git (`https`, путь, ref), папка на диске или текст SKILL.md с файлами. Скилл сначала
//! собирается в `DATA_DIR/skills/staging/<id>/` (ничего не запускается), у него ищется лицензия
//! (GPL/AGPL/LGPL/NC/SSPL для проприетарного проекта — отказ с причиной), проверка безопасности
//! (`security_scan.rs`), карточка владельцу. После одобрения скилл ложится в `.claude/skills/<имя>/`
//! репозитория проекта, а строка — в `.claude/skills/README.md` (источник, коммит, лицензия, проверка):
//! * git `merge`: коммит в отдельной ветке во временном worktree (`slvs/skill-…`), затем fast-forward в
//!   рабочую ветку, если основное дерево на ней и чистое (иначе ветка остаётся — слить вручную);
//! * git `ask`: в репозиторий ничего не пишется — готовый diff в `DATA_DIR/skills/patches/<id>.patch`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::board::gitops::git;
use crate::config::GitPolicy;
use crate::security_scan::{Target, Verdict};
use crate::Desk;

pub const TOOL_NAMES: [&str; 4] = ["list_skills", "add_skill", "update_skill", "remove_skill"];
const MAX_FILES: usize = 500;
const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn is_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}

fn src_props() -> Value {
    let s = |d: &str| json!({ "type": "string", "description": d });
    json!({
        "name": s("skill name (folder .claude/skills/<name>); without it — from SKILL.md"),
        "git_url": s("git source: https repository URL"),
        "path": s("skill folder inside the repository"),
        "ref": s("branch, tag or commit (default — the default branch)"),
        "local_path": s("source on disk: a folder with SKILL.md"),
        "skill_md": s("own skill: full SKILL.md text (with frontmatter name, description)"),
        "files": { "type": "object", "additionalProperties": { "type": "string" }, "description": "own skill: other files {path: text}" },
        "repo": s("project repository (for multi-repo projects)"),
        "target": s("project (default); harness is not supported"),
        "note": s("why the project needs the skill"),
    })
}

pub fn curator_tools() -> Vec<Value> {
    vec![
        tool("list_skills", "Project skills (.claude/skills in repositories): name, description; cards pending with the owner.", json!({}), &[]),
        tool("add_skill", "Add a skill to the project: git (git_url+path+ref), a folder (local_path) or your own (skill_md+files). License, security check, a card to the owner; in projects with git merge — a panel commit, otherwise a diff.", src_props(), &[]),
        tool("update_skill", "Replace a skill with a new version (same sources as add_skill).", src_props(), &["name"]),
        tool("remove_skill", "Remove a skill (via a card to the owner).", json!({ "name": { "type": "string" }, "repo": { "type": "string" } }), &["name"]),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Update,
    Remove,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// `git`, `local`, `inline`.
    pub kind: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
}

impl Source {
    fn label(&self) -> String {
        match self.kind.as_str() {
            "git" => {
                let mut s = self.url.clone().unwrap_or_default();
                if let Some(p) = &self.path {
                    s.push_str(&format!(" ({p})"));
                }
                if let Some(c) = &self.commit {
                    s.push_str(&format!(" `{}`", &c[..c.len().min(7)]));
                }
                s
            }
            "local" => format!("папка {}", self.path.clone().unwrap_or_default()),
            _ => "свой (куратор)".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillChange {
    pub id: String,
    pub op: Op,
    pub name: String,
    pub repo: String,
    pub source: Source,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub license_file: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    pub by: String,
    pub at: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub scan: Option<Verdict>,
    /// Папка собранного скилла (staging).
    #[serde(default)]
    pub staging: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub repo: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillList {
    pub skills: Vec<SkillInfo>,
    pub pending: Vec<SkillChange>,
    /// `merge` — коммит панели, `ask` — только diff.
    pub git: String,
}

#[derive(Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    pending: Vec<SkillChange>,
}

static LOCK: Mutex<()> = Mutex::new(());

fn store_file(desk: &Desk, pid: &str) -> PathBuf {
    desk.paths.data_dir.join("skills").join("projects").join(format!("{}.json", crate::project_mcp::safe(pid)))
}
fn load(desk: &Desk, pid: &str) -> StoreFile {
    std::fs::read_to_string(store_file(desk, pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
fn save(desk: &Desk, pid: &str, s: &StoreFile) -> anyhow::Result<()> {
    crate::project_mcp::write_private(&store_file(desk, pid), &serde_json::to_string_pretty(s)?)?;
    Ok(())
}
fn update<T>(desk: &Desk, pid: &str, f: impl FnOnce(&mut StoreFile) -> T) -> anyhow::Result<T> {
    let _g = LOCK.lock().unwrap();
    let mut s = load(desk, pid);
    let r = f(&mut s);
    save(desk, pid, &s)?;
    Ok(r)
}

// ---------- лицензии ----------

/// Лицензия по тексту файла (SPDX-подобное имя).
pub fn detect_license(text: &str) -> Option<String> {
    let t = text.to_ascii_lowercase();
    let checks: [(&str, &str); 14] = [
        ("gnu affero general public", "AGPL-3.0"),
        ("gnu lesser general public", "LGPL"),
        ("gnu library general public", "LGPL"),
        ("gnu general public license", "GPL"),
        ("server side public license", "SSPL"),
        ("noncommercial", "CC-BY-NC"),
        ("non-commercial", "CC-BY-NC"),
        ("by-nc", "CC-BY-NC"),
        ("apache license", "Apache-2.0"),
        ("mozilla public license", "MPL-2.0"),
        ("permission is hereby granted, free of charge", "MIT"),
        ("redistribution and use in source and binary forms", "BSD"),
        ("this is free and unencumbered software", "Unlicense"),
        ("permission to use, copy, modify, and/or distribute", "ISC"),
    ];
    for (k, v) in checks {
        if t.contains(k) {
            return Some(v.into());
        }
    }
    if t.contains("cc0") {
        return Some("CC0-1.0".into());
    }
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    match first.to_ascii_lowercase().as_str() {
        "mit" | "mit license" => Some("MIT".into()),
        s if s.starts_with("apache-2.0") => Some("Apache-2.0".into()),
        _ => None,
    }
}

/// Лицензия запрещает закрытое коммерческое использование (копилефт или «не коммерческое»).
pub fn non_permissive(spdx: &str) -> bool {
    let s = spdx.to_ascii_uppercase();
    s.contains("GPL") || s.contains("NC") && s.contains("CC") || s.contains("SSPL")
}

/// Проект проприетарный: в LICENSE «proprietary», «all rights reserved», «все права защищены» — или лицензии нет.
pub fn proprietary(repo: &Path) -> bool {
    let text = ["LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING"].iter().find_map(|f| std::fs::read_to_string(repo.join(f)).ok());
    match text {
        None => true,
        Some(t) => {
            let l = t.to_lowercase();
            l.contains("proprietary") || l.contains("all rights reserved") || l.contains("все права защищены") || detect_license(&t).is_none()
        }
    }
}

fn frontmatter(text: &str) -> (Option<String>, String, Option<String>) {
    let mut name = None;
    let mut desc = String::new();
    let mut license = None;
    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                let Some((k, v)) = line.split_once(':') else { continue };
                let v = v.trim().trim_matches(['"', '\'']).to_string();
                match k.trim() {
                    "name" => name = Some(v),
                    "description" => desc = v,
                    "license" => license = Some(v),
                    _ => {}
                }
            }
        }
    }
    (name, desc, license)
}

fn find_license(dirs: &[&Path]) -> Option<(String, PathBuf)> {
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.file_name().is_some_and(|n| { let n = n.to_string_lossy().to_ascii_uppercase(); n.starts_with("LICENSE") || n.starts_with("LICENCE") || n.starts_with("COPYING") })).collect();
        files.sort();
        for f in files {
            if let Some(l) = std::fs::read_to_string(&f).ok().as_deref().and_then(detect_license) {
                return Some((l, f));
            }
        }
    }
    None
}

// ---------- проект ----------

fn git_policy(desk: &Desk, pid: &str) -> anyhow::Result<GitPolicy> {
    Ok(crate::projects::require_work_project(&desk.config(), pid)?.git)
}

/// Репозитории проекта (git) — папки проекта и репозитории доски.
pub(crate) fn repos(desk: &Desk, pid: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(ctx) = crate::board::project_ctx(&desk.config(), pid) {
        out.extend(ctx.repos.iter().map(|(_, p)| PathBuf::from(p)));
    }
    for d in crate::project_mcp::ops::project_dirs(desk, pid)? {
        if d.join(".git").exists() && !out.contains(&d) {
            out.push(d);
        }
    }
    Ok(out)
}

fn pick_repo(desk: &Desk, pid: &str, want: Option<&str>) -> anyhow::Result<PathBuf> {
    let all = repos(desk, pid)?;
    match want {
        Some(w) => all.into_iter().find(|r| r.to_string_lossy() == w || r.file_name().is_some_and(|n| n.to_string_lossy() == w)).ok_or_else(|| anyhow!("У проекта нет репозитория {w}")),
        None => all.into_iter().next().ok_or_else(|| anyhow!("У проекта нет git-репозитория для скиллов")),
    }
}

pub fn list(desk: &Desk, pid: &str) -> anyhow::Result<SkillList> {
    let mut skills = Vec::new();
    for r in repos(desk, pid)? {
        let dir = r.join(".claude/skills");
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
        entries.sort();
        for p in entries {
            let (name, desc, _) = frontmatter(&std::fs::read_to_string(p.join("SKILL.md")).unwrap_or_default());
            let dir_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            skills.push(SkillInfo { name: name.filter(|n| !n.is_empty()).unwrap_or(dir_name), description: desc, repo: r.to_string_lossy().into_owned() });
        }
    }
    Ok(SkillList { skills, pending: load(desk, pid).pending, git: if git_policy(desk, pid)? == GitPolicy::Merge { "merge".into() } else { "ask".into() } })
}

// ---------- сборка ----------

fn safe_rel(p: &str) -> anyhow::Result<PathBuf> {
    let path = Path::new(p);
    if path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) || p.trim().is_empty() {
        bail!("Путь файла скилла {p}: только внутри папки скилла");
    }
    Ok(path.to_path_buf())
}

fn tree_stats(dir: &Path) -> (usize, u64, Vec<String>) {
    let mut files = Vec::new();
    let mut bytes = 0;
    fn walk(base: &Path, d: &Path, files: &mut Vec<String>, bytes: &mut u64) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, files, bytes);
            } else if p.is_file() {
                *bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                files.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().into_owned());
            }
        }
    }
    walk(dir, dir, &mut files, &mut bytes);
    files.sort();
    (files.len(), bytes, files)
}

fn sarg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Собрать скилл из источника в `staging/<id>/skill`; вернуть изменение (без проверки).
async fn stage(desk: &Arc<Desk>, pid: &str, op: Op, a: &Value, by: &str) -> anyhow::Result<SkillChange> {
    if sarg(a, "target").is_some_and(|t| t != "project") {
        bail!("target: только project — скиллы харнеса через панель не добавляются");
    }
    let repo = pick_repo(desk, pid, sarg(a, "repo"))?;
    let id = format!("skill-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let root = desk.paths.data_dir.join("skills").join("staging").join(&id);
    let skill = root.join("skill");
    std::fs::create_dir_all(&skill)?;
    let mut warnings = Vec::new();
    let mut license: Option<(String, Option<PathBuf>)> = None;
    let source = if let Some(url) = sarg(a, "git_url") {
        let u = reqwest::Url::parse(url).map_err(|e| anyhow!("git_url: {e}"))?;
        if u.scheme() != "https" {
            bail!("git_url: только https");
        }
        let checkout = root.join("repo");
        std::fs::create_dir_all(&checkout)?;
        let r = sarg(a, "ref").unwrap_or("HEAD");
        git(&checkout, &["init", "-q"]).await?;
        git(&checkout, &["remote", "add", "origin", url]).await?;
        git(&checkout, &["-c", "protocol.file.allow=never", "fetch", "-q", "--depth", "1", "origin", r]).await.map_err(|e| anyhow!("Не скачать {url} {r}: {e:#}"))?;
        git(&checkout, &["-c", "core.hooksPath=/dev/null", "checkout", "-q", "FETCH_HEAD"]).await?;
        let commit = git(&checkout, &["rev-parse", "HEAD"]).await.ok();
        let sub = match sarg(a, "path") {
            Some(p) => checkout.join(safe_rel(p)?),
            None => checkout.clone(),
        };
        if !sub.join("SKILL.md").is_file() {
            bail!("В {url} {} нет SKILL.md", sarg(a, "path").unwrap_or("(корень)"));
        }
        crate::security_scan::copy_tree(&sub, &skill)?;
        license = find_license(&[&sub, &checkout]).map(|(l, f)| (l, Some(f)));
        Source { kind: "git".into(), url: Some(url.into()), path: sarg(a, "path").map(String::from), git_ref: sarg(a, "ref").map(String::from), commit }
    } else if let Some(p) = sarg(a, "local_path") {
        let p = PathBuf::from(p);
        if !p.is_absolute() || !p.join("SKILL.md").is_file() {
            bail!("local_path: полный путь к папке со SKILL.md");
        }
        let bad = [".ssh", ".gnupg", ".aws", ".config/gcloud"].iter().any(|d| p.starts_with(desk.env.home().join(d))) || p.starts_with(&desk.paths.data_dir);
        if bad {
            bail!("local_path: папка с секретами");
        }
        crate::security_scan::copy_tree(&p, &skill)?;
        license = find_license(&[&p]).map(|(l, f)| (l, Some(f)));
        Source { kind: "local".into(), path: Some(p.to_string_lossy().into_owned()), ..Source::default() }
    } else if let Some(md) = sarg(a, "skill_md") {
        std::fs::write(skill.join("SKILL.md"), md)?;
        if let Some(files) = a.get("files").and_then(Value::as_object) {
            for (rel, text) in files {
                let rel = safe_rel(rel)?;
                let dst = skill.join(&rel);
                if let Some(d) = dst.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(dst, text.as_str().unwrap_or(""))?;
            }
        }
        Source { kind: "inline".into(), ..Source::default() }
    } else {
        bail!("Нужен источник: git_url (+path, ref), local_path или skill_md");
    };
    let _ = std::fs::remove_dir_all(root.join("repo"));
    let (n, bytes, files) = tree_stats(&skill);
    if n > MAX_FILES || bytes > MAX_BYTES {
        bail!("Скилл слишком большой: {n} файлов, {} КБ (не больше {MAX_FILES} и {} КБ)", bytes / 1024, MAX_BYTES / 1024);
    }
    let (fm_name, desc, fm_license) = frontmatter(&std::fs::read_to_string(skill.join("SKILL.md")).unwrap_or_default());
    let name = sarg(a, "name").map(String::from).or(fm_name).unwrap_or_default();
    if !crate::project_mcp::valid_name(&name) {
        bail!("Имя скилла «{name}»: латиница, цифры, - и _ (name в аргументах или в frontmatter SKILL.md)");
    }
    if desc.is_empty() {
        warnings.push("В SKILL.md нет description — Claude не поймёт, когда его брать.".into());
    }
    if license.is_none() {
        license = fm_license.map(|l| (l, None));
    }
    let exists = repo.join(".claude/skills").join(&name).join("SKILL.md").is_file();
    match op {
        Op::Add if exists => bail!("Скилл {name} уже есть — update_skill заменит его"),
        Op::Update if !exists => bail!("Скилла {name} нет — add_skill"),
        _ => {}
    }
    let lic_name = license.as_ref().map(|(l, _)| l.clone());
    if let Some(l) = &lic_name {
        if non_permissive(l) && proprietary(&repo) {
            let _ = std::fs::remove_dir_all(&root);
            bail!("Лицензия {l} не подходит: проект проприетарный, а {l} требует открыть код или запрещает коммерческое использование");
        }
    } else if source.kind != "inline" {
        warnings.push("Лицензия не найдена — без неё брать чужой скилл можно только по решению владельца.".into());
    }
    Ok(SkillChange {
        id,
        op,
        name,
        repo: repo.to_string_lossy().into_owned(),
        source,
        description: desc,
        license: lic_name,
        license_file: license.and_then(|(_, f)| f).map(|f| f.to_string_lossy().into_owned()),
        files,
        note: sarg(a, "note").map(String::from),
        by: by.into(),
        at: crate::util::iso_now(),
        warnings,
        scan: Some(Verdict::running()),
        staging: Some(skill.to_string_lossy().into_owned()),
    })
}

/// Подать изменение скилла: сборка, проверка безопасности (в фоне), карточка владельцу.
pub async fn submit(desk: &Arc<Desk>, pid: &str, op: Op, a: &Value, by: &str) -> anyhow::Result<Value> {
    let c = if op == Op::Remove {
        let name = sarg(a, "name").ok_or_else(|| anyhow!("Нужен name"))?.to_string();
        let repo = pick_repo(desk, pid, sarg(a, "repo"))?;
        if !repo.join(".claude/skills").join(&name).is_dir() {
            bail!("Скилла {name} нет в {}", repo.display());
        }
        SkillChange { id: format!("skill-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), op, name, repo: repo.to_string_lossy().into_owned(), source: Source::default(), description: String::new(), license: None, license_file: None, files: vec![], note: sarg(a, "note").map(String::from), by: by.into(), at: crate::util::iso_now(), warnings: vec![], scan: None, staging: None }
    } else {
        stage(desk, pid, op, a, by).await?
    };
    update(desk, pid, |s| s.pending.push(c.clone()))?;
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    if c.scan.is_some() {
        let (d, p, id) = (desk.clone(), pid.to_string(), c.id.clone());
        let h = tokio::spawn(async move { scan(&d, &p, &id).await });
        if cfg!(test) {
            let _ = h.await;
        }
    }
    Ok(json!({ "status": "pending", "change_id": c.id, "name": c.name, "op": c.op, "license": c.license, "files": c.files.len(), "warnings": c.warnings, "note": "Проверка безопасности, потом карточка владельцу в окне «MCP» проекта (раздел «Скиллы»)." }))
}

async fn scan(desk: &Arc<Desk>, pid: &str, id: &str) {
    let Some(c) = load(desk, pid).pending.into_iter().find(|c| c.id == id) else { return };
    let Some(dir) = c.staging.clone() else { return };
    let v = desk
        .scanner
        .scan(Target {
            project: pid,
            kind: "skill",
            name: &c.name,
            dir: Path::new(&dir),
            skill_dirs: crate::project_mcp::ops::scan_skill_dirs(desk, pid),
            search: crate::project_mcp::ops::search_path(desk),
            llm_env: crate::project_mcp::ops::llm_env_for(desk, pid),
        })
        .await;
    // Как у проекта с играми: отчёт ещё и в файлах проекта, `skills-scan/`.
    if let Some(r) = &v.report {
        let dst = desk.board.knowledge_dir(pid).join("skills-scan");
        if std::fs::create_dir_all(&dst).is_ok() {
            let _ = std::fs::copy(r, dst.join(format!("{}.json", c.name)));
        }
    }
    let status = v.status.clone();
    let _ = update(desk, pid, |s| {
        if let Some(x) = s.pending.iter_mut().find(|x| x.id == id) {
            x.scan = Some(v);
        }
    });
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    if crate::board::native(&desk.config(), pid) {
        if let Some(s) = crate::board::session::alive(desk, desk.board.get(pid).curator.session_id.as_deref()) {
            let _ = desk.claude().post_notice(&s.id, &format!("S.L.V.S.: скилл «{}» ждёт владельца (проверка: {status}) — окно «MCP» проекта.", c.name)).await;
        }
    }
}

// ---------- применение ----------

const README_HEAD: &str = "## Добавлены через S.L.V.S.\n\n| Скилл | Источник, лицензия | Проверка |\n|---|---|---|\n";

/// Строка скилла в `.claude/skills/README.md` (раздел «Добавлены через S.L.V.S.»); `None` — убрать.
pub fn readme_with(text: &str, name: &str, row: Option<&str>) -> String {
    let key = format!("| `{name}` |");
    let mut lines: Vec<String> = text.lines().filter(|l| !l.starts_with(&key)).map(String::from).collect();
    if let Some(row) = row {
        let start = lines.iter().position(|l| l.trim() == "## Добавлены через S.L.V.S.");
        match start {
            Some(i) => {
                // Конец таблицы раздела: первая не-таблица после заголовка таблицы.
                let mut j = i + 1;
                while j < lines.len() && (lines[j].trim().is_empty() || !lines[j].starts_with('|')) && !lines[j].starts_with("## ") {
                    j += 1;
                }
                while j < lines.len() && lines[j].starts_with('|') {
                    j += 1;
                }
                lines.insert(j, row.to_string());
            }
            None => {
                if lines.is_empty() {
                    lines.push("# Скиллы Claude для проекта".into());
                }
                lines.push(String::new());
                lines.extend(README_HEAD.trim_end().lines().map(String::from));
                lines.push(row.to_string());
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn readme_row(c: &SkillChange) -> String {
    let scan = c.scan.as_ref().map(|v| format!("{} {} ({})", v.scanner.clone().unwrap_or_else(|| "не проверено".into()), v.status.to_uppercase(), &v.at[..v.at.len().min(10)])).unwrap_or_else(|| "не проверено".into());
    let lic = c.license.clone().unwrap_or_else(|| "лицензия не найдена".into());
    let lic_file = c.license_file.as_ref().map(|_| format!(" (`LICENSE-{}`)", c.name)).unwrap_or_default();
    format!("| `{}` | {}, {lic}{lic_file} | {scan} |", c.name, c.source.label())
}

/// Записать изменение в дерево `wt` (worktree репозитория).
fn write_into(wt: &Path, c: &SkillChange) -> anyhow::Result<()> {
    let skills = wt.join(".claude/skills");
    let dst = skills.join(&c.name);
    let _ = std::fs::remove_dir_all(&dst);
    let lic = skills.join(format!("LICENSE-{}", c.name));
    let readme = skills.join("README.md");
    let text = std::fs::read_to_string(&readme).unwrap_or_default();
    if c.op == Op::Remove {
        let _ = std::fs::remove_file(&lic);
        if readme.exists() {
            std::fs::write(&readme, readme_with(&text, &c.name, None))?;
        }
        return Ok(());
    }
    let staging = c.staging.as_deref().ok_or_else(|| anyhow!("Нет собранного скилла"))?;
    crate::security_scan::copy_tree(Path::new(staging), &dst)?;
    if let Some(f) = &c.license_file {
        let _ = std::fs::copy(f, &lic);
    }
    std::fs::write(&readme, readme_with(&text, &c.name, Some(&readme_row(c))))?;
    Ok(())
}

/// Одобренное изменение → репозиторий (merge: коммит и fast-forward) или diff (ask).
async fn apply(desk: &Arc<Desk>, pid: &str, c: &SkillChange) -> anyhow::Result<Value> {
    let repo = PathBuf::from(&c.repo);
    let policy = git_policy(desk, pid)?;
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let branch = format!("slvs/skill-{}-{stamp}", c.name);
    let wt = desk.paths.data_dir.join("skills").join("worktrees").join(&c.id);
    let base = crate::board::gitops::current_branch(&repo).await;
    let wt_s = wt.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-q", "-b", &branch, &wt_s, "HEAD"]).await?;
    let r: anyhow::Result<Value> = async {
        write_into(&wt, c)?;
        git(&wt, &["add", "-A", ".claude/skills"]).await?;
        if policy == GitPolicy::Ask {
            let diff = git(&wt, &["diff", "--cached", "--binary"]).await?;
            let file = desk.paths.data_dir.join("skills").join("patches").join(format!("{}.patch", c.id));
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, format!("{diff}\n"))?;
            return Ok(json!({ "mode": "diff", "patch": file.to_string_lossy(), "note": format!("Проект с git ask: в репозиторий ничего не записано. Применить: git -C {} apply {}", repo.display(), file.display()) }));
        }
        let verb = match c.op {
            Op::Add => "добавлен",
            Op::Update => "обновлён",
            Op::Remove => "убран",
        };
        let subject = crate::board::conventions::panel_commit(desk, pid, &repo, &format!("Скилл {}: {verb} (S.L.V.S.)", c.name));
        let msg = format!("{subject}\n\nИсточник: {}\nЛицензия: {}\nПроверка: {}", c.source.label(), c.license.clone().unwrap_or_else(|| "не найдена".into()), c.scan.as_ref().map(|v| v.status.clone()).unwrap_or_else(|| "—".into()));
        git(&wt, &["commit", "-q", "-m", &msg]).await?;
        let commit = git(&wt, &["rev-parse", "--short", "HEAD"]).await?;
        Ok(json!({ "mode": "commit", "branch": branch, "commit": commit }))
    }
    .await;
    let _ = git(&repo, &["worktree", "remove", "--force", &wt_s]).await;
    let mut r = match r {
        Ok(v) => v,
        Err(e) => {
            let _ = git(&repo, &["branch", "-D", &branch]).await;
            return Err(e);
        }
    };
    if r["mode"] == "diff" {
        let _ = git(&repo, &["branch", "-D", &branch]).await;
        return Ok(r);
    }
    // Fast-forward в рабочую ветку, только если основное дерево на ней и чистое.
    let clean = git(&repo, &["status", "--porcelain"]).await.map(|s| s.trim().is_empty()).unwrap_or(false);
    match base {
        Some(b) if clean => match git(&repo, &["merge", "--ff-only", "-q", &branch]).await {
            Ok(_) => {
                let _ = git(&repo, &["branch", "-d", &branch]).await;
                r["merged"] = json!(b);
            }
            Err(e) => r["note"] = json!(format!("Ветка {branch} не влилась fast-forward ({e:#}) — слейте её вручную")),
        },
        _ => r["note"] = json!(format!("Основное дерево не чистое или не на ветке — скилл в ветке {branch}, слейте её вручную")),
    }
    Ok(r)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub allow: bool,
    #[serde(default)]
    pub override_reason: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

pub async fn decide(desk: &Arc<Desk>, pid: &str, id: &str, d: Decision) -> anyhow::Result<Value> {
    let c = load(desk, pid).pending.into_iter().find(|c| c.id == id).ok_or_else(|| anyhow!("Запроса {id} нет (уже решён?)"))?;
    let override_reason = d.override_reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(String::from);
    if d.allow {
        if let Some(v) = &c.scan {
            if !v.done() {
                bail!("Проверка безопасности ещё идёт — дождитесь итога");
            }
            if v.blocking() && override_reason.is_none() {
                bail!("{}", crate::project_mcp::ops::block_reason(v));
            }
        }
    }
    update(desk, pid, |s| s.pending.retain(|x| x.id != id))?;
    let result = if d.allow {
        if let Some(r) = &override_reason {
            tracing::warn!("скиллы {pid}: «{}» одобрен вопреки проверке безопасности: {r}", c.name);
        }
        let r = apply(desk, pid, &c).await;
        if let Err(e) = &r {
            // Не вышло — карточка возвращается.
            let _ = update(desk, pid, |s| s.pending.push(c.clone()));
            bail!("{e:#}");
        }
        r?
    } else {
        json!({ "denied": true })
    };
    if let Some(st) = &c.staging {
        if let Some(root) = Path::new(st).parent() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    if c.by == "curator" {
        let text = if d.allow { format!("[скиллы] Владелец одобрил «{}»: {}", c.name, result) } else { format!("[скиллы] Владелец отклонил «{}»{}", c.name, d.reason.map(|r| format!(": {r}")).unwrap_or_default()) };
        crate::board::session::post_curator(desk, pid, &text, false).await;
    }
    Ok(json!({ "result": result, "list": list(desk, pid)? }))
}

pub async fn curator_call(desk: &Arc<Desk>, pid: &str, name: &str, a: &Value) -> anyhow::Result<Value> {
    match name {
        "list_skills" => Ok(serde_json::to_value(list(desk, pid)?)?),
        "add_skill" => submit(desk, pid, Op::Add, a, "curator").await,
        "update_skill" => submit(desk, pid, Op::Update, a, "curator").await,
        "remove_skill" => submit(desk, pid, Op::Remove, a, "curator").await,
        _ => bail!("Инструмент {name} недоступен"),
    }
}

// ---------- API ----------

fn reply<T: Serialize>(r: anyhow::Result<T>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response(),
    }
}

/// `GET /api/projects/:pid/skills`.
pub async fn route_list(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    reply(list(&desk, &pid))
}

/// `POST /api/projects/:pid/skills`: те же поля, что у `add_skill` (+ `update: true`).
pub async fn route_add(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a: Value = serde_json::from_slice(&b).unwrap_or(json!({}));
    let op = if a.get("update").and_then(Value::as_bool) == Some(true) { Op::Update } else { Op::Add };
    reply(submit(&desk, &pid, op, &a, "owner").await)
}

/// `DELETE /api/projects/:pid/skills/:name`.
pub async fn route_delete(State(desk): State<Arc<Desk>>, UrlPath((pid, name)): UrlPath<(String, String)>) -> Response {
    reply(submit(&desk, &pid, Op::Remove, &json!({ "name": name }), "owner").await)
}

/// `POST /api/projects/:pid/skills/pending/:id`: `{ allow, overrideReason?, reason? }`.
pub async fn route_decide(State(desk): State<Arc<Desk>>, UrlPath((pid, id)): UrlPath<(String, String)>, b: Bytes) -> Response {
    let d: Decision = serde_json::from_slice(&b).unwrap_or_default();
    reply(decide(&desk, &pid, &id, d).await)
}
