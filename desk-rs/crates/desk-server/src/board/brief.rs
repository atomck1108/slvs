//! Знания проекта: короткая справка о репозиториях в промптах агентов задач и куратора, чтобы каждый
//! агент не исследовал репозиторий заново (структура, как собрать и проверить, правила, уроки).
//!
//! - **Карта** (детерминированная, дёшево): верхние папки и модули, команды сборки и проверки из
//!   манифестов (`Cargo.toml`, `package.json`, `Makefile`, `pyproject.toml`, `go.mod`, `project.godot`) и CI
//!   (`.github/workflows`, `.gitlab-ci.yml`), правила из `AGENTS.md`/`CONTRIBUTING.md` (не `CLAUDE.md`: его
//!   Claude Code загружает сам). Каждая часть ограничена несколькими КБ. Собирается при запуске сессии;
//!   изменилась структура (слияние добавило модуль, манифест) — отпечаток другой, карта новая.
//! - **Выжимка** (по желанию, `knowledge.summary`): дешёвая модель маршрутизатора сжимает карту (до 600 токенов
//!   ответа), в фоне после смены карты.
//! - **Уроки**: агент передаёт 1–3 урока в `report(lessons)` (или строками «Урок: …» в отчёте); после
//!   возврата задачи панель просит урок о нём, а не дал — пишет сама при слиянии (`qa.rs`). Повтор урока
//!   поднимает его вес; хранится не больше [`LESSONS_CAP`], уходят сначала лёгкие, из них — старые.
//!   Уроки читают только модели и каждый ход, поэтому они по-английски: агентов об этом просит промпт, а
//!   урок с кириллицей (старый, от владельца или агента не по правилу) панель один раз переводит дешёвой
//!   моделью ([`translate_lessons`]) и ставит признак `en` — повторно такой урок не переводится.
//!   С ключом BotHub (эмбеддинги, `crate::embed`) почти тот же по смыслу урок (пересказ, перевод)
//!   тоже считается повтором, а в промпт идут [`LESSONS_TOP`] уроков, ближайших к задаче (агенту) или к
//!   открытым задачам доски (куратору). Векторы — в `lessons.vec.json` рядом с `brief.json`.
//! - **Заметки владельца** и уроки правятся на странице «Настройки проекта» (раздел «Знания проекта»).
//!
//! Справка встаёт в конец системного промпта сессии (`append`) — он не меняется до конца сессии, так что
//! кэш промпта не сбивается. Выключается настройкой проекта `knowledge: false`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

use super::{store, ProjectCtx};

pub const LESSONS_CAP: usize = 20;
/// Столько уроков, ближайших по смыслу к задаче, идёт в промпт, когда доступны эмбеддинги BotHub
/// (`crate::embed`); без них — все.
pub const LESSONS_TOP: usize = 6;
const MAP_CAP: usize = 6000;
const SECTION_CAP: usize = 2000;
const NOTES_CAP: usize = 3000;
const MODULE_DIRS: [&str; 9] = ["crates", "packages", "apps", "src", "lib", "modules", "services", "cmd", "internal"];
const SKIP_DIRS: [&str; 12] = ["node_modules", "target", "dist", "build", "out", "vendor", "__pycache__", "venv", ".venv", "coverage", "bin", "obj"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lesson {
    pub at: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Откуда урок: «#12 · проверка не прошла» (возврат задачи, `qa.rs`); `None` — агент сам.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Сколько раз урок повторился (0 и 1 — один раз): тяжёлые уходят последними.
    #[serde(skip_serializing_if = "is_zero")]
    pub weight: u32,
    /// Урок по-английски (панель его перевела): повторно не переводится, даже если в нём осталась
    /// кириллица (название кнопки, цитата).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub en: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Есть ли в тексте кириллица (урок без неё уже английский — переводить нечего).
pub fn has_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

impl Lesson {
    pub fn weight(&self) -> u32 {
        self.weight.max(1)
    }
    /// Урок ждёт разового перевода на английский.
    pub fn needs_translation(&self) -> bool {
        !self.en && has_cyrillic(&self.text)
    }
}

/// `DATA_DIR/projects/<проект>/brief.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Brief {
    pub map: String,
    /// Отпечаток карты (смена структуры — новая карта, выжимка устарела).
    pub sig: String,
    pub generated_at: Option<String>,
    pub summary: Option<String>,
    /// Для какой карты выжимка.
    pub summary_sig: Option<String>,
    pub notes: String,
    pub lessons: Vec<Lesson>,
}

fn path(desk: &Desk, pid: &str) -> PathBuf {
    desk.board.knowledge_dir(pid).join("brief.json")
}

/// Кеш векторов уроков (`crate::embed::Cache`).
pub fn vectors_path(desk: &Desk, pid: &str) -> PathBuf {
    desk.board.knowledge_dir(pid).join("lessons.vec.json")
}

pub fn load(desk: &Desk, pid: &str) -> Brief {
    std::fs::read_to_string(path(desk, pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(desk: &Desk, pid: &str, b: &Brief) -> anyhow::Result<()> {
    crate::util::write_json_pretty(&path(desk, pid), b)
}

fn lock() -> &'static std::sync::Mutex<()> {
    static L: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

fn update<R>(desk: &Desk, pid: &str, f: impl FnOnce(&mut Brief) -> R) -> anyhow::Result<R> {
    let _g = lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut b = load(desk, pid);
    let r = f(&mut b);
    save(desk, pid, &b)?;
    Ok(r)
}

// ---------- карта ----------

fn clip_block(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let mut end = cap;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let cut = s[..end].rfind('\n').unwrap_or(end);
    format!("{}\n…", &s[..cut])
}

fn entries(dir: &Path) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<(String, bool)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().ok()?.is_dir();
            let hidden = name.starts_with('.') && name != ".github" && name != ".gitlab-ci.yml";
            (!hidden && !(is_dir && SKIP_DIRS.contains(&name.as_str()))).then_some((name, is_dir))
        })
        .collect();
    v.sort();
    v
}

/// Папки, где искать манифесты: корень и подпапки первого уровня (`desk-rs/Cargo.toml`, `web/package.json`).
fn manifest_dirs(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![root.to_path_buf()];
    for (n, d) in entries(root).into_iter().take(30) {
        if d {
            v.push(root.join(&n));
            // Ещё уровень для `workspaCE/web` и подобных.
            for (n2, d2) in entries(&root.join(&n)).into_iter().take(15) {
                if d2 && root.join(&n).join(&n2).join("package.json").exists() {
                    v.push(root.join(&n).join(&n2));
                }
            }
        }
    }
    v
}

fn rel(root: &Path, p: &Path) -> String {
    let r = p.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
    if r.is_empty() { ".".into() } else { r }
}

fn build_commands(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in manifest_dirs(root) {
        let at = rel(root, &d);
        let cd = if at == "." { String::new() } else { format!("cd {at} && ") };
        if d.join("Cargo.toml").exists() {
            out.push(format!("{at}: Rust — `{cd}cargo build`, `cargo test`, `cargo clippy --all-targets`"));
        }
        if let Some(pkg) = std::fs::read_to_string(d.join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            let near = |f: &str| d.join(f).exists() || d.parent().is_some_and(|p| p.join(f).exists()) || root.join(f).exists();
            let pm = if near("yarn.lock") {
                "yarn"
            } else if near("pnpm-lock.yaml") {
                "pnpm"
            } else {
                "npm run"
            };
            let scripts: Vec<String> = pkg["scripts"]
                .as_object()
                .map(|o| o.keys().filter(|k| ["build", "test", "typecheck", "lint", "check", "dev", "e2e"].iter().any(|w| k.starts_with(w))).take(8).map(|k| format!("`{pm} {k}`")).collect())
                .unwrap_or_default();
            if !scripts.is_empty() {
                out.push(format!("{at}: JS — {cd}{}", scripts.join(", ")));
            }
        }
        if let Ok(mk) = std::fs::read_to_string(d.join("Makefile")) {
            let targets: Vec<String> = mk
                .lines()
                .filter_map(|l| l.split_once(':').map(|x| x.0).filter(|t| !t.is_empty() && !t.starts_with(['.', '\t', ' ', '#']) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')))
                .take(8)
                .map(|t| format!("`make {t}`"))
                .collect();
            if !targets.is_empty() {
                out.push(format!("{at}: Makefile — {cd}{}", targets.join(", ")));
            }
        }
        if d.join("pyproject.toml").exists() || d.join("setup.py").exists() {
            out.push(format!("{at}: Python — `{cd}pytest`"));
        }
        if d.join("go.mod").exists() {
            out.push(format!("{at}: Go — `{cd}go build ./...`, `go test ./...`"));
        }
        if d.join("project.godot").exists() {
            out.push(format!("{at}: Godot — `godot --headless --path {at} --import`"));
        }
    }
    out
}

fn ci_commands(root: &Path) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(".github/workflows")).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml")).collect()).unwrap_or_default();
    files.sort();
    files.push(root.join(".gitlab-ci.yml"));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for f in files {
        let Ok(t) = std::fs::read_to_string(&f) else { continue };
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for l in t.lines().map(str::trim) {
            let cmd = l.strip_prefix("run:").or_else(|| l.strip_prefix("- run:")).or_else(|| l.strip_prefix("script:")).map(str::trim).unwrap_or("");
            if cmd.is_empty() || cmd == "|" || cmd == ">" || cmd.starts_with("echo") {
                continue;
            }
            let cmd: String = cmd.chars().take(140).collect();
            if seen.insert(cmd.clone()) && out.len() < 12 {
                out.push(format!("{name}: `{cmd}`"));
            }
        }
    }
    out
}

fn conventions(root: &Path) -> String {
    let claude = root.join("CLAUDE.md").exists();
    let mut out = String::new();
    if claude {
        out.push_str("Claude Code loads the repository CLAUDE.md itself — the project rules are there.\n");
    }
    for f in ["AGENTS.md", "CONTRIBUTING.md"] {
        // AGENTS.md, подключённый из CLAUDE.md (`@AGENTS.md`) или названный в нём (харнес, загруженный
        // глобально через ~/.claude), тоже уже в контексте.
        if claude && std::fs::read_to_string(root.join("CLAUDE.md")).is_ok_and(|t| t.contains(f)) {
            continue;
        }
        if let Ok(t) = std::fs::read_to_string(root.join(f)) {
            let body: String = t.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
            out.push_str(&format!("{f} (beginning):\n{}\n", clip_block(&body, 1200)));
        }
    }
    clip_block(&out, SECTION_CAP)
}

fn structure(root: &Path) -> String {
    let top = entries(root);
    let mut out = format!("Top level: {}\n", top.iter().take(40).map(|(n, d)| if *d { format!("{n}/") } else { n.clone() }).collect::<Vec<_>>().join(", "));
    for (n, _) in top.iter().filter(|(_, d)| *d).take(14) {
        let inner = entries(&root.join(n));
        if inner.is_empty() {
            continue;
        }
        let list: Vec<String> = inner.iter().take(16).map(|(m, d)| if *d { format!("{m}/") } else { m.clone() }).collect();
        let more = if inner.len() > 16 { format!(" … {} more", inner.len() - 16) } else { String::new() };
        out.push_str(&format!("{n}/: {}{more}\n", list.join(", ")));
        // Папки модулей на уровень глубже (`desk-rs/crates/`, `web/src/`).
        for (m, _) in inner.iter().filter(|(m, d)| *d && MODULE_DIRS.contains(&m.as_str())).take(3) {
            let deep = entries(&root.join(n).join(m));
            if !deep.is_empty() {
                let list: Vec<String> = deep.iter().take(20).map(|(x, d)| if *d { format!("{x}/") } else { x.clone() }).collect();
                out.push_str(&format!("{n}/{m}/: {}\n", list.join(", ")));
            }
        }
    }
    clip_block(&out, SECTION_CAP)
}

/// Карта репозиториев проекта (детерминированная).
pub fn build_map(ctx: &ProjectCtx) -> String {
    let mut out = String::new();
    for (name, dir) in ctx.repos.iter().take(4) {
        let root = Path::new(dir);
        if !root.is_dir() {
            continue;
        }
        out.push_str(&format!("### Repository {name} ({dir})\n"));
        out.push_str(&structure(root));
        let build = build_commands(root);
        if !build.is_empty() {
            out.push_str(&format!("Build and checks:\n- {}\n", clip_block(&build.join("\n- "), SECTION_CAP)));
        }
        let ci = ci_commands(root);
        if !ci.is_empty() {
            out.push_str(&format!("CI:\n- {}\n", clip_block(&ci.join("\n- "), SECTION_CAP)));
        }
        let conv = conventions(root);
        if !conv.is_empty() {
            out.push_str(&conv);
        }
        out.push('\n');
    }
    clip_block(out.trim_end(), MAP_CAP)
}

fn sig_of(text: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(text.as_bytes()))[..16].to_string()
}

/// Карта сейчас: пересобрать, если структура изменилась (новые модули, манифесты, CI).
pub fn refresh(desk: &std::sync::Arc<Desk>, ctx: &ProjectCtx) -> Brief {
    let map = build_map(ctx);
    let sig = sig_of(&map);
    let cur = load(desk, &ctx.id);
    if cur.sig == sig && !cur.map.is_empty() {
        return cur;
    }
    let b = update(desk, &ctx.id, |b| {
        b.map = map;
        b.sig = sig.clone();
        b.generated_at = Some(store::now());
        b.clone()
    })
    .unwrap_or(cur);
    if super::tuning::get(desk, &ctx.id).knowledge_summary {
        let (d, pid, map) = (desk.clone(), ctx.id.clone(), b.map.clone());
        tokio::spawn(async move { summarize(&d, &pid, &map, &sig).await });
    }
    b
}

/// Задание выжимки: справку читают только модели, каждый ход — по-английски.
pub(crate) const SUMMARY_SYSTEM: &str = "Condense the repository reference for a programming agent: 5–10 lines in English — what is where, how to build and check. Only facts from the reference, nothing invented.";

/// Выжимка карты дешёвой моделью (маршрутизатора), с пределом токенов ответа.
async fn summarize(desk: &Desk, pid: &str, map: &str, sig: &str) {
    let Ok(target) = crate::cliproxy::cliproxy_target(&*desk.env) else { return };
    for m in &desk.config().router.models {
        let body = json!({
            "model": m,
            "max_tokens": 600,
            "temperature": 0,
            "messages": [
                { "role": "system", "content": SUMMARY_SYSTEM },
                { "role": "user", "content": map },
            ],
        });
        if let Ok(text) = crate::model_router::spend_as(pid, "service/brief", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, std::time::Duration::from_secs(30))).await {
            let text = clip_block(text.trim(), 2500);
            let _ = update(desk, pid, |b| {
                if b.sig == sig {
                    b.summary = Some(text);
                    b.summary_sig = Some(sig.to_string());
                }
            });
            return;
        }
    }
}

// ---------- уроки ----------

fn words(s: &str) -> BTreeSet<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2).map(String::from).collect()
}

/// Урок повторяет уже записанный (тот же набор слов на 80 %, или один содержит другой).
fn duplicate(a: &str, b: &str) -> bool {
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return a.trim().eq_ignore_ascii_case(b.trim());
    }
    let inter = wa.intersection(&wb).count();
    let union = wa.union(&wb).count();
    inter * 5 >= union * 4 || inter == wa.len() || inter == wb.len()
}

/// Уроки из отчёта агента: параметр `lessons` и строки «Урок: …».
pub fn lessons_from(text: &str, explicit: &[String]) -> Vec<String> {
    let mut v: Vec<String> = explicit.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    for l in text.lines().map(str::trim) {
        let l = l.trim_start_matches(['-', '*', ' ']);
        for p in ["Урок:", "урок:", "Lesson:", "lesson:"] {
            if let Some(rest) = l.strip_prefix(p) {
                if !rest.trim().is_empty() {
                    v.push(rest.trim().to_string());
                }
            }
        }
    }
    v.truncate(3);
    v
}

/// Добавить уроки: без повторов, не больше [`LESSONS_CAP`]. Возвращает, сколько новых.
pub async fn add_lessons(desk: &Desk, pid: &str, task: Option<&str>, list: &[String]) -> usize {
    add_lessons_from(desk, pid, task, None, list).await
}

/// То же с источником («#12 · проверка не прошла»). Повтор поднимает вес урока (новая формулировка
/// заменяет старую — свежее точнее); сверх [`LESSONS_CAP`] уходит самый лёгкий, из равных — старый.
/// Повтор — по словам, а с эмбеддингами BotHub ещё и по смыслу ([`crate::embed::SIMILAR`]).
pub async fn add_lessons_from(desk: &Desk, pid: &str, task: Option<&str>, source: Option<&str>, list: &[String]) -> usize {
    if list.is_empty() || !super::tuning::get(desk, pid).knowledge {
        return 0;
    }
    let near = tokio::time::timeout(crate::embed::BUDGET, similar_vectors(desk, pid, list)).await.ok().flatten();
    let same = |a: &str, b: &str| duplicate(a, b) || near.as_ref().is_some_and(|m| matches!((m.get(a), m.get(b)), (Some(x), Some(y)) if crate::embed::cosine(x, y) >= crate::embed::SIMILAR));
    update(desk, pid, |b| merge_lessons_by(&mut b.lessons, task, source, list, &same)).unwrap_or(0)
}

/// Векторы «сравнения пары» для нынешних уроков и новых (кеш рядом с уроками); без эмбеддингов — `None`.
async fn similar_vectors(desk: &Desk, pid: &str, list: &[String]) -> Option<std::collections::HashMap<String, Vec<f32>>> {
    let e = crate::embed::get(desk).await?;
    let mut texts: Vec<String> = load(desk, pid).lessons.into_iter().map(|l| l.text).collect();
    texts.extend(list.iter().map(|l| store::clip(l.trim(), 300)).filter(|t| !t.is_empty()));
    let v = crate::embed::vectors(&*e, &vectors_path(desk, pid), crate::embed::Kind::Same, &texts).await?;
    Some(texts.into_iter().zip(v).collect())
}

/// Слить уроки в список (без файла): повторы — вес, сверх предела — лёгкие и старые уходят.
pub fn merge_lessons(lessons: &mut Vec<Lesson>, task: Option<&str>, source: Option<&str>, list: &[String]) -> usize {
    merge_lessons_by(lessons, task, source, list, &duplicate)
}

/// [`merge_lessons`] со своим признаком повтора `same`.
pub fn merge_lessons_by(lessons: &mut Vec<Lesson>, task: Option<&str>, source: Option<&str>, list: &[String], same: &dyn Fn(&str, &str) -> bool) -> usize {
    let mut n = 0;
    for l in list {
        let text = store::clip(l.trim(), 300);
        if text.is_empty() {
            continue;
        }
        let mut weight = 1;
        let mut old_source = None;
        lessons.retain(|x| {
            let dup = same(&x.text, &text);
            if dup {
                weight += x.weight();
                old_source = old_source.take().or(x.source.clone());
            }
            !dup
        });
        let source = source.map(String::from).or(old_source);
        let en = !has_cyrillic(&text);
        lessons.push(Lesson { at: store::now(), text, task: task.map(String::from), source, weight: if weight > 1 { weight } else { 0 }, en });
        n += 1;
    }
    while lessons.len() > LESSONS_CAP {
        let lightest = lessons.iter().enumerate().min_by_key(|(i, l)| (l.weight(), *i)).map(|(i, _)| i).unwrap_or(0);
        lessons.remove(lightest);
    }
    n
}

/// Номера уроков (по порядку списка), ближайших к `query`: не больше [`LESSONS_TOP`]. `None` — брать
/// все: уроков не больше предела, запроса нет, нет ключа BotHub или он не ответил.
pub async fn pick_lessons(desk: &Desk, pid: &str, lessons: &[Lesson], query: &str) -> Option<Vec<usize>> {
    pick_lessons_top(desk, pid, lessons, query, LESSONS_TOP).await
}

/// [`pick_lessons`] с пределом `top`.
async fn pick_lessons_top(desk: &Desk, pid: &str, lessons: &[Lesson], query: &str, top: usize) -> Option<Vec<usize>> {
    if lessons.len() <= top || query.trim().is_empty() {
        return None;
    }
    let texts: Vec<String> = lessons.iter().map(|l| l.text.clone()).collect();
    // Тот же запрос и те же уроки — тот же отбор: подъём куратора после перезапуска панели не ждёт
    // ключа BotHub и сети, а промпт остаётся прежним (кэш промпта провайдера не ломается).
    let key = pick_key(&desk.bothub.config.embed_model, top, query, &texts);
    let memo_path = picks_path(desk, pid);
    if let Some(p) = load_picks(&memo_path).into_iter().find(|(k, _)| *k == key).map(|(_, p)| p) {
        return Some(p);
    }
    let e = crate::embed::get(desk).await?;
    let docs = crate::embed::vectors(&*e, &vectors_path(desk, pid), crate::embed::Kind::Doc, &texts).await?;
    let q = crate::embed::one(&*e, crate::embed::Kind::Query, query).await?;
    let mut picked: Vec<usize> = crate::embed::rank(&q, &docs).into_iter().take(top).map(|(i, _)| i).collect();
    picked.sort_unstable();
    remember_pick(&memo_path, key, &picked);
    Some(picked)
}

/// Готовые отборы уроков (`pick_lessons_top`): ключ запроса и уроков → номера.
fn picks_path(desk: &Desk, pid: &str) -> PathBuf {
    desk.board.knowledge_dir(pid).join("lessons.picks.json")
}

/// Сколько последних отборов помнить на проект (куратор и агенты задач — у каждого свой запрос).
const PICKS_KEPT: usize = 32;

fn pick_key(model: &str, top: usize, query: &str, texts: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(format!("{model}\0{top}\0{query}\0").as_bytes());
    for t in texts {
        h.update(t.as_bytes());
        h.update([0u8]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn load_picks(path: &Path) -> Vec<(String, Vec<usize>)> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn remember_pick(path: &Path, key: String, picked: &[usize]) {
    let mut all = load_picks(path);
    all.retain(|(k, _)| *k != key);
    all.insert(0, (key, picked.to_vec()));
    all.truncate(PICKS_KEPT);
    let Ok(text) = serde_json::to_string(&all) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Запрос куратора для отбора уроков: открытые задачи доски (названия и начало описаний).
pub fn curator_query(desk: &Desk, pid: &str) -> String {
    let board = desk.board.get(pid);
    let mut open: Vec<&super::store::Task> = board.tasks.iter().filter(|t| t.status != "done").collect();
    open.sort_by_key(|t| std::cmp::Reverse(t.number));
    open.iter().take(15).map(|t| format!("{} {}", t.title, store::clip(&t.description, 200))).collect::<Vec<_>>().join("\n")
}

// ---------- перевод уроков ----------

/// Модели для перевода: `board.memory.summarizer`, иначе маршрутизатора, иначе доступные из цепочки агента задачи.
async fn translator_models(desk: &std::sync::Arc<Desk>, pid: &str) -> Vec<String> {
    let cfg = &desk.config().board.memory.summarizer;
    if !cfg.is_empty() {
        return cfg.clone();
    }
    if desk.config().router.enabled && !desk.config().router.models.is_empty() {
        return desk.config().router.models.iter().take(2).cloned().collect();
    }
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    desk.failover.usable(&*env, pid, crate::failover::Role::Task).await.into_iter().take(2).collect()
}

const TRANSLATE_SYSTEM: &str = "Translate lessons for coding agents from Russian into English. Keep code, paths, commands, identifiers, numbers and quoted UI labels («…») exactly as they are; keep the meaning and the brevity. Reply with ONLY a JSON array of strings: one translation per lesson, same order and count.";

/// Переводы из ответа модели: JSON-массив строк ровно на `n` уроков (обёртка ```json снимается).
pub fn parse_translations(text: &str, n: usize) -> Option<Vec<String>> {
    let (a, b) = (text.find('[')?, text.rfind(']')?);
    let v: Vec<String> = serde_json::from_str(text.get(a..=b)?).ok()?;
    (v.len() == n).then_some(v)
}

/// Подставить переводы: урок, чей текст всё ещё равен исходному (`originals[i]`), получает `out[i]`
/// и признак `en`. Пустой перевод оставляет текст, но признак ставит (не переводить по кругу).
pub fn apply_translations(lessons: &mut [Lesson], originals: &[String], out: &[String]) -> usize {
    let mut n = 0;
    for l in lessons.iter_mut().filter(|l| !l.en) {
        if let Some(i) = originals.iter().position(|o| *o == l.text) {
            if let Some(t) = out.get(i).map(|t| t.trim()).filter(|t| !t.is_empty()) {
                l.text = store::clip(t, 300);
            }
            l.en = true;
            n += 1;
        }
    }
    n
}

/// Перевести уроки с кириллицей на английский одним вызовом дешёвой модели и сохранить переведёнными.
/// Возвращает, сколько уроков переведено; переводить нечего — `Ok(0)` без вызова модели.
pub async fn translate_lessons(desk: &std::sync::Arc<Desk>, pid: &str) -> anyhow::Result<usize> {
    let todo: Vec<String> = load(desk, pid).lessons.iter().filter(|l| l.needs_translation()).map(|l| l.text.clone()).collect();
    if todo.is_empty() {
        return Ok(0);
    }
    let models = translator_models(desk, pid).await;
    if models.is_empty() {
        anyhow::bail!("нет модели для перевода уроков");
    }
    let target = crate::cliproxy::cliproxy_target(&*desk.env)?;
    let mut errors = Vec::new();
    for m in &models {
        let body = json!({
            "model": m,
            "max_tokens": 4000,
            "temperature": 0,
            "messages": [
                { "role": "system", "content": TRANSLATE_SYSTEM },
                { "role": "user", "content": serde_json::to_string(&todo)? },
            ],
        });
        match crate::model_router::spend_as(pid, "service/lessons", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, std::time::Duration::from_secs(60))).await {
            Ok(text) => match parse_translations(&text, todo.len()) {
                Some(out) => {
                    let n = update(desk, pid, |b| apply_translations(&mut b.lessons, &todo, &out))?;
                    tracing::info!("знания {pid}: уроки переведены на английский ({n}) моделью {m}");
                    return Ok(n);
                }
                None => errors.push(format!("{m}: ответ не массив из {} строк", todo.len())),
            },
            Err(e) => errors.push(format!("{m}: {e:#}")),
        }
    }
    anyhow::bail!("{}", errors.join("; "))
}

/// Есть уроки без перевода — перевести в фоне. Не чаще раза в 10 минут на проект (неудача не
/// повторяется на каждом запуске сессии); удачный перевод снимает уроки из очереди насовсем.
fn translate_soon(desk: &std::sync::Arc<Desk>, pid: &str, b: &Brief) {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    static LAST: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Instant>>> = std::sync::OnceLock::new();
    // Без рантайма tokio (синхронный вызов, тест) фоновый перевод не запустить — подождёт следующей сессии.
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    if !b.lessons.iter().any(Lesson::needs_translation) {
        return;
    }
    let key = path(desk, pid);
    {
        let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if last.get(&key).is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
            return;
        }
        last.insert(key, Instant::now());
    }
    let (d, pid) = (desk.clone(), pid.to_string());
    rt.spawn(async move {
        if let Err(e) = translate_lessons(&d, &pid).await {
            tracing::warn!("знания {pid}: перевод уроков: {e:#}");
        }
    });
}

// ---------- в промпт ----------

pub const OPEN: &str = "<project-knowledge>";

/// Текст справки для системного промпта. `task` — агенту задачи (с просьбой об уроках).
pub fn render(b: &Brief, task: bool) -> String {
    render_picked(b, None, task)
}

/// То же, но из уроков только `picked` (номера по порядку списка; `None` — все).
pub fn render_picked(b: &Brief, picked: Option<&[usize]>, task: bool) -> String {
    render_with(b, picked, task, false)
}

/// Уроков сильной модели (`prompt_tier.rs`): короче блок, только самое близкое к задаче.
pub const LESSONS_SHORT: usize = 4;

/// Самые повторяемые уроки (при равенстве — новее), номера по порядку списка; `None` — их не больше `top`.
fn heaviest(lessons: &[Lesson], top: usize) -> Option<Vec<usize>> {
    if lessons.len() <= top {
        return None;
    }
    let mut idx: Vec<usize> = (0..lessons.len()).collect();
    idx.sort_by_key(|i| (std::cmp::Reverse(lessons[*i].weight()), std::cmp::Reverse(*i)));
    idx.truncate(top);
    idx.sort_unstable();
    Some(idx)
}

/// Справка; `compact` — короткие заголовки и просьба об уроках (сильной модели).
fn render_with(b: &Brief, picked: Option<&[usize]>, task: bool, compact: bool) -> String {
    let head = if compact { "Project knowledge (from the S.L.V.S. panel):" } else { "Project knowledge (collected by the S.L.V.S. panel; do not re-research what is here — get straight to work):" };
    let mut s = format!("\n\n{OPEN}\n{head}\n");
    if let Some(sum) = b.summary.as_deref().filter(|_| b.summary_sig.as_deref() == Some(b.sig.as_str())) {
        s.push_str(&format!("Summary:\n{sum}\n\n"));
    }
    s.push_str(&b.map);
    if !b.notes.trim().is_empty() {
        s.push_str(&format!("\n\nOwner's notes:\n{}", clip_block(b.notes.trim(), NOTES_CAP)));
    }
    if !b.lessons.is_empty() {
        let lessons: Vec<&Lesson> = match picked {
            Some(p) => p.iter().filter_map(|i| b.lessons.get(*i)).collect(),
            None => b.lessons.iter().collect(),
        };
        if compact {
            s.push_str("\n\nLessons from past tasks:\n");
        } else if lessons.len() < b.lessons.len() {
            s.push_str(&format!("\n\nLessons from past tasks (the {} of {} closest to this work by meaning):\n", lessons.len(), b.lessons.len()));
        } else {
            s.push_str("\n\nLessons from past tasks:\n");
        }
        s.push_str(&lessons.iter().map(|l| if l.weight() > 1 { format!("- {} (repeated {} times)", l.text, l.weight()) } else { format!("- {}", l.text) }).collect::<Vec<_>>().join("\n"));
    }
    if task && compact {
        s.push_str("\n\nFinal report: 1–3 new project lessons in English (pitfalls, non-obvious build, where things are), or none.");
    } else if task {
        s.push_str("\n\nIn the final report pass lessons (in English): 1–3 short lessons about the project that are not here and would save the next agent time (non-obvious build, a pitfall, where things are). Nothing to add — pass none.");
    }
    s.push_str("\n</project-knowledge>");
    s
}

/// Справка в промпт сессии; пусто — выключено настройкой проекта. `query` — о чём работа (задача
/// агента, открытые задачи куратора): по нему отбираются уроки, когда доступны эмбеддинги BotHub.
/// `tier` — класс модели агента (`prompt_tier.rs`): сильной — компактный блок и не больше
/// [`LESSONS_SHORT`] уроков (без эмбеддингов — самые повторяемые, а не все).
pub async fn block(desk: &std::sync::Arc<Desk>, ctx: &ProjectCtx, task: bool, query: &str, tier: super::prompt_tier::Tier) -> String {
    if !super::tuning::get(desk, &ctx.id).knowledge {
        return String::new();
    }
    let b = refresh(desk, ctx);
    translate_soon(desk, &ctx.id, &b);
    if b.map.is_empty() && b.notes.trim().is_empty() && b.lessons.is_empty() {
        return String::new();
    }
    // Сеть не держит сборку промпта: не успели — все уроки, как раньше.
    let compact = tier == super::prompt_tier::Tier::Short;
    let top = if compact { LESSONS_SHORT } else { LESSONS_TOP };
    let picked = tokio::time::timeout(crate::embed::BUDGET, pick_lessons_top(desk, &ctx.id, &b.lessons, query, top)).await.ok().flatten();
    let picked = if compact { picked.or_else(|| heaviest(&b.lessons, top)) } else { picked };
    render_with(&b, picked.as_deref(), task, compact)
}

// ---------- HTTP ----------

fn err(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(400, format!("{e}"))
}

fn view(desk: &Desk, pid: &str) -> Value {
    let b = load(desk, pid);
    let t = super::tuning::get(desk, pid);
    json!({
        "enabled": t.knowledge,
        "summaryEnabled": t.knowledge_summary,
        "map": b.map,
        "generatedAt": b.generated_at,
        "summary": b.summary.filter(|_| b.summary_sig.as_deref() == Some(b.sig.as_str())),
        "notes": b.notes,
        "lessons": b.lessons,
        "lessonsCap": LESSONS_CAP,
        "chars": render(&load(desk, pid), true).chars().count(),
    })
}

/// `GET /api/p/:pid/board/brief`
async fn route_get(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    Ok(Json(view(&desk, &pid)).into_response())
}

#[derive(Deserialize)]
struct EditBody {
    notes: Option<String>,
    /// Уроки целиком, по одному в строке (правка владельца).
    lessons: Option<Vec<String>>,
}

/// `POST /api/p/:pid/board/brief {notes?, lessons?}` — правка владельца; действует с новых сессий.
async fn route_edit(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let b: EditBody = serde_json::from_slice(&bytes).map_err(err)?;
    update(&desk, &pid, |x| {
        if let Some(n) = b.notes {
            x.notes = clip_block(n.trim(), NOTES_CAP);
        }
        if let Some(list) = b.lessons {
            let old = std::mem::take(&mut x.lessons);
            for l in list.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).take(LESSONS_CAP) {
                let keep = old.iter().find(|o| o.text == l).cloned();
                x.lessons.push(keep.unwrap_or(Lesson { at: store::now(), text: store::clip(l, 300), en: !has_cyrillic(l), ..Lesson::default() }));
            }
        }
    })
    .map_err(err)?;
    Ok(Json(view(&desk, &pid)).into_response())
}

/// `POST /api/p/:pid/board/brief/refresh` — пересобрать карту сейчас.
async fn route_refresh(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let ctx = super::project_ctx(&desk.config(), &pid).ok_or_else(|| ApiError::new(404, "У проекта нет репозиториев"))?;
    let _ = update(&desk, &pid, |b| b.sig.clear());
    refresh(&desk, &ctx);
    Ok(Json(view(&desk, &pid)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/brief", get(route_get).post(route_edit))
        .route("/api/p/{pid}/board/brief/refresh", post(route_refresh))
}

#[cfg(test)]
pub(crate) mod tests;
