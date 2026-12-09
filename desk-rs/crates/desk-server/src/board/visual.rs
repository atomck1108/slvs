//! Визуальные проверки задач с интерфейсом: снимки «до» и «после» и карта разницы.
//!
//! Проверка вида `screenshot` у проекта (`quality.visual` в записи проекта, «Проверка перед слиянием»):
//! ```json
//! "visual": { "checks": [{ "name": "меню", "command": "… \"$VISUAL_OUT/menu.png\" …", "onlyIf": "*.gd, *.tscn",
//!                          "dir": "", "threshold": 0.5, "timeout": 900 }],
//!             "failOnDiff": false }
//! ```
//! Команда кладёт PNG в папку `$VISUAL_OUT` (или в `dir` своего дерева — тогда панель их копирует).
//! Идёт, только если в ветке задачи поменялись файлы под `onlyIf`: для базы («до» — во временном
//! worktree коммита базы, кэш по коммиту) и для ветки задачи («после» — в её worktree). Сравнение —
//! по пикселям (доля изменившихся, средняя и наибольшая разница), карта разницы — PNG.
//!
//! - Снимок «после» не получился — задача возвращается, как при упавшей проверке.
//! - «До» не получился — сравнения нет, задаче не в упрёк (пометка на странице).
//! - Разница сверх порога сама задачу не держит: снимки уходят независимому ревьюеру (ревью тогда
//!   зовётся и в режиме «для крупных правок»), а если ревью выключено — куратору и владельцу (страница
//!   задачи). `failOnDiff: true` — разница сверх порога возвращает задачу.
//!
//! Файлы — `DATA_DIR/visual/<проект>/`: `base/<коммит>-<команда>/<проверка>/`, `tasks/<задача>/…`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::claude_api::InlineImage;
use crate::Desk;

use super::quality::{self, Check, CheckResult};
use super::store::{self, Task};
use super::{gitops, ProjectCtx};

/// Пиксель изменился, если какой-то канал отличается больше чем на столько.
pub const TOLERANCE: u8 = 8;
/// Порог по умолчанию: доля изменившихся пикселей, %.
pub const DEFAULT_THRESHOLD: f64 = 0.5;
/// Картинки ревьюеру: не шире, не больше пар.
const REVIEW_WIDTH: u32 = 1024;
const REVIEW_PAIRS: usize = 2;

// ---------- настройки ----------

#[derive(Debug, Clone, PartialEq)]
pub struct ShotCheck {
    pub name: String,
    pub command: String,
    pub only_if: Vec<String>,
    /// Папка снимков в дереве (относительно корня); пусто — `$VISUAL_OUT`.
    pub dir: String,
    /// Порог доли изменившихся пикселей, %.
    pub threshold: f64,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct VisualConfig {
    pub checks: Vec<ShotCheck>,
    pub fail_on_diff: bool,
}

fn globs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        Value::String(s) => s.split([',', ' ', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        _ => vec![],
    }
}

impl VisualConfig {
    pub fn from_value(v: &Value) -> VisualConfig {
        let checks = v["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let command = c["command"].as_str().map(str::trim).filter(|s| !s.is_empty())?.to_string();
                let name = c["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| store::clip(&command, 40));
                let dir = c["dir"].as_str().map(|s| s.trim().trim_matches('/').to_string()).filter(|s| !s.split('/').any(|p| p == "..")).unwrap_or_default();
                Some(ShotCheck {
                    name,
                    command,
                    only_if: globs(&c["onlyIf"]),
                    dir,
                    threshold: c["threshold"].as_f64().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x.min(100.0)).unwrap_or(DEFAULT_THRESHOLD),
                    timeout: Duration::from_secs(c["timeout"].as_u64().map(|n| n.clamp(1, 4 * 3600)).unwrap_or(900)),
                })
            })
            .collect();
        VisualConfig { checks, fail_on_diff: v["failOnDiff"].as_bool().unwrap_or(false) }
    }

    pub fn for_project(desk: &Desk, pid: &str) -> VisualConfig {
        let entry = crate::project_store::stored_project(&desk.paths.data_dir, pid);
        VisualConfig::from_value(entry.as_ref().map(|e| &e["quality"]["visual"]).unwrap_or(&Value::Null))
    }
}

pub fn configured(desk: &Desk, pid: &str) -> bool {
    !VisualConfig::for_project(desk, pid).checks.is_empty()
}

// ---------- сравнение ----------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffStats {
    /// Доля изменившихся пикселей, % (от большей из площадей).
    pub changed_pct: f64,
    /// Средняя разница по всем пикселям (наибольший канал), 0–255.
    pub mean_delta: f64,
    pub max_delta: u8,
    pub size_changed: bool,
    pub width: u32,
    pub height: u32,
}

/// Разница двух снимков и карта разницы: «после» приглушённым серым, изменившееся — красным.
pub fn diff_images(before: &RgbaImage, after: &RgbaImage, tol: u8) -> (DiffStats, RgbaImage) {
    let (w, h) = (before.width().max(after.width()), before.height().max(after.height()));
    let mut heat = RgbaImage::new(w, h);
    let (mut changed, mut sum, mut max) = (0u64, 0u64, 0u8);
    for y in 0..h {
        for x in 0..w {
            let a = (x < before.width() && y < before.height()).then(|| before.get_pixel(x, y));
            let b = (x < after.width() && y < after.height()).then(|| after.get_pixel(x, y));
            let d = match (a, b) {
                (Some(a), Some(b)) => (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0),
                _ => 255,
            };
            sum += d as u64;
            max = max.max(d);
            let gray = b.or(a).map(|p| ((p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10) as u8).unwrap_or(0);
            let dim = 40 + gray / 4;
            if d > tol {
                changed += 1;
                let k = 140u16 + d as u16 * 115 / 255;
                heat.put_pixel(x, y, Rgba([k.min(255) as u8, dim / 3, dim / 3, 255]));
            } else {
                heat.put_pixel(x, y, Rgba([dim, dim, dim, 255]));
            }
        }
    }
    let n = (w as u64 * h as u64).max(1);
    let stats = DiffStats {
        changed_pct: (changed as f64 * 10000.0 / n as f64).round() / 100.0,
        mean_delta: (sum as f64 * 100.0 / n as f64).round() / 100.0,
        max_delta: max,
        size_changed: before.dimensions() != after.dimensions(),
        width: w,
        height: h,
    };
    (stats, heat)
}

// ---------- прогон ----------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageDiff {
    pub name: String,
    /// Пути относительно папки проекта в `visual/` (для `GET …/visual/file?path=`).
    pub before: Option<String>,
    pub after: String,
    pub heat: Option<String>,
    #[serde(flatten)]
    pub stats: DiffStats,
    /// Разница сверх порога (или снимок новый).
    pub over: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShotRun {
    pub name: String,
    pub command: String,
    pub ok: bool,
    pub skipped: bool,
    pub threshold: f64,
    pub secs: f64,
    /// Почему «после» не получилось.
    pub error: Option<String>,
    pub tail: String,
    /// «До» не получилось или не с чем сравнить.
    pub base_note: Option<String>,
    pub images: Vec<ImageDiff>,
}

/// Последний визуальный прогон задачи (страница задачи).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VisualRun {
    pub at: String,
    /// Коммит базы, с которым сравнивали.
    pub base: String,
    /// `ok` (разницы сверх порога нет), `diff`, `fail`, `skipped`.
    pub status: String,
    pub checks: Vec<ShotRun>,
}

/// Итог для ворот.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub run: Option<VisualRun>,
    /// Вернуть задачу: (причина, сообщение агенту).
    pub fail: Option<(String, String)>,
    /// Разница сверх порога.
    pub over: bool,
    /// Ревьюеру: до, после, карта (уменьшенные).
    pub images: Vec<InlineImage>,
    /// Текст ревьюеру: какие снимки и насколько отличаются.
    pub summary: String,
    /// Абсолютные пути «после» и карт (заметка куратору, если ревью выключено).
    pub files: Vec<String>,
}

fn safe(s: &str) -> String {
    let v: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    v.chars().take(60).collect()
}

pub fn root(desk: &Desk, pid: &str) -> PathBuf {
    desk.paths.data_dir.join("visual").join(safe(pid))
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default()
}

fn hash8(s: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(s.as_bytes()))[..8].to_string()
}

fn pngs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png"))).collect()).unwrap_or_default();
    v.sort();
    v
}

fn fresh_dir(p: &Path) -> std::io::Result<()> {
    if p.exists() {
        std::fs::remove_dir_all(p)?;
    }
    std::fs::create_dir_all(p)
}

/// Прогнать команду снимков в дереве `tree`; снимки — в `out`. `Err` — вывод и причина.
async fn render(tree: &Path, c: &ShotCheck, out: &Path, env: &[(String, String)]) -> (CheckResult, Result<usize, String>) {
    if let Err(e) = fresh_dir(out) {
        return (CheckResult::default(), Err(format!("папка снимков: {e}")));
    }
    let mut env = env.to_vec();
    env.push(("VISUAL_OUT".into(), out.to_string_lossy().into_owned()));
    let check = Check { name: c.name.clone(), command: c.command.clone(), timeout: c.timeout, ..Default::default() };
    let r = quality::run_check(tree, &check, &env).await;
    if !r.ok {
        let why = if r.timed_out { "таймаут".to_string() } else { format!("код {}", r.exit.map_or("—".into(), |x| x.to_string())) };
        return (r, Err(format!("команда снимков упала ({why})")));
    }
    if !c.dir.is_empty() {
        for p in pngs(&tree.join(&c.dir)) {
            if let Some(n) = p.file_name() {
                let _ = std::fs::copy(&p, out.join(n));
            }
        }
    }
    let n = pngs(out).len();
    if n == 0 {
        let at = if c.dir.is_empty() { "$VISUAL_OUT".to_string() } else { c.dir.clone() };
        return (r, Err(format!("команда прошла, но PNG в {at} нет")));
    }
    (r, Ok(n))
}

fn base_lock() -> &'static tokio::sync::Mutex<()> {
    static L: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// Снимки базы: из кэша по коммиту и команде, иначе — во временном worktree коммита базы.
pub async fn base_shots(desk: &Desk, pid: &str, repo: &Path, sha: &str, c: &ShotCheck, env: &[(String, String)]) -> Result<PathBuf, String> {
    let _g = base_lock().lock().await;
    let key = format!("{}-{}", &sha[..sha.len().min(12)], hash8(&format!("{}\n{}", c.command, c.dir)));
    let dir = root(desk, pid).join("base").join(key);
    let shots = dir.join("shots");
    let meta = dir.join("meta.json");
    if let Some(m) = std::fs::read_to_string(&meta).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        return match m["error"].as_str() {
            Some(e) => Err(format!("{e} (из кэша)")),
            None => Ok(shots),
        };
    }
    let tmp = root(desk, pid).join("tmp").join(format!("wt-{}", hash8(&format!("{sha}{}", dir.display()))));
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::create_dir_all(tmp.parent().unwrap_or(&tmp));
    let tmp_s = tmp.to_string_lossy().into_owned();
    let _ = gitops::git(repo, &["worktree", "prune"]).await;
    let res = match gitops::git(repo, &["worktree", "add", "--detach", "-f", &tmp_s, sha]).await {
        Err(e) => Err(format!("worktree базы не завести: {}", quality::tail(&format!("{e:#}"), 300))),
        Ok(_) => {
            let (r, got) = render(&tmp, c, &shots, env).await;
            got.map_err(|e| format!("{e}: {}", quality::tail(&r.tail, 400)))
        }
    };
    let _ = gitops::git(repo, &["worktree", "remove", "--force", &tmp_s]).await;
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::create_dir_all(&dir);
    let m = match &res {
        Ok(_) => json!({ "sha": sha, "at": store::now() }),
        Err(e) => json!({ "sha": sha, "at": store::now(), "error": e }),
    };
    let _ = std::fs::write(&meta, m.to_string());
    res.map(|_| shots)
}

fn png_b64(img: &RgbaImage) -> Option<InlineImage> {
    use base64::Engine;
    let img = if img.width() > REVIEW_WIDTH {
        let h = (img.height() as u64 * REVIEW_WIDTH as u64 / img.width() as u64).max(1) as u32;
        image::imageops::resize(img, REVIEW_WIDTH, h, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).ok()?;
    Some(InlineImage { mime: "image/png".into(), data: base64::engine::general_purpose::STANDARD.encode(buf) })
}

fn open(p: &Path) -> Option<RgbaImage> {
    image::open(p).ok().map(|i| i.to_rgba8())
}

/// Визуальные проверки задачи в её worktree: «до» (база), «после», разница.
pub async fn run(desk: &Desk, pid: &str, t: &Task, wt: &Path, base: &str, changed: &[String], env: &[(String, String)]) -> Outcome {
    let cfg = VisualConfig::for_project(desk, pid);
    let mut out = Outcome::default();
    if cfg.checks.is_empty() {
        return out;
    }
    let root = root(desk, pid);
    let tdir = root.join("tasks").join(safe(&t.id));
    let sha = gitops::git(wt, &["rev-parse", base]).await.map(|s| s.trim().to_string()).unwrap_or_default();
    let repo = t.repo.clone().map(PathBuf::from).unwrap_or_else(|| wt.to_path_buf());
    let mut run = VisualRun { at: store::now(), base: sha.clone(), status: "skipped".into(), checks: vec![] };
    let mut summary = Vec::new();
    let mut fails = Vec::new();
    for c in &cfg.checks {
        let mut sr = ShotRun { name: c.name.clone(), command: c.command.clone(), threshold: c.threshold, ..ShotRun::default() };
        if !c.only_if.is_empty() && !quality::any_match(&c.only_if, changed) {
            sr.ok = true;
            sr.skipped = true;
            run.checks.push(sr);
            continue;
        }
        let cdir = tdir.join(safe(&c.name));
        let after = cdir.join("after");
        let heat_dir = cdir.join("diff");
        let started = std::time::Instant::now();
        let (r, got) = render(wt, c, &after, env).await;
        sr.tail = quality::tail(&r.tail, 2000);
        sr.secs = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
        if let Err(e) = got {
            sr.error = Some(e.clone());
            fails.push(format!("### {} (`{}`)\n{e}\n```\n{}\n```", c.name, c.command, quality::tail(&r.tail, 1500)));
            run.checks.push(sr);
            continue;
        }
        sr.ok = true;
        let before = if sha.is_empty() { Err("коммит базы не найден".to_string()) } else { base_shots(desk, pid, &repo, &sha, c, env).await };
        let _ = fresh_dir(&heat_dir);
        for a in pngs(&after) {
            let name = a.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut d = ImageDiff { name: name.clone(), after: rel(&root, &a), ..ImageDiff::default() };
            match &before {
                Ok(bdir) if bdir.join(&name).exists() => {
                    let b = bdir.join(&name);
                    d.before = Some(rel(&root, &b));
                    if let (Some(bi), Some(ai)) = (open(&b), open(&a)) {
                        let (st, heat) = diff_images(&bi, &ai, TOLERANCE);
                        let hp = heat_dir.join(&name);
                        if heat.save(&hp).is_ok() {
                            d.heat = Some(rel(&root, &hp));
                        }
                        d.over = st.size_changed || st.changed_pct > c.threshold;
                        d.stats = st;
                        if d.over && out.images.len() < REVIEW_PAIRS * 3 {
                            out.images.extend([png_b64(&bi), png_b64(&ai), png_b64(&heat)].into_iter().flatten());
                        }
                    }
                }
                Ok(_) => {
                    d.over = true;
                    d.stats.changed_pct = 100.0;
                    if let Some(ai) = open(&a) {
                        d.stats.width = ai.width();
                        d.stats.height = ai.height();
                        if out.images.len() < REVIEW_PAIRS * 3 {
                            out.images.extend(png_b64(&ai));
                        }
                    }
                }
                Err(_) => {}
            }
            if d.over {
                out.files.push(a.to_string_lossy().into_owned());
                if let Some(h) = &d.heat {
                    out.files.push(root.join(h).to_string_lossy().into_owned());
                }
                let what = if d.before.is_none() { "новый снимок (в базе нет)".to_string() } else { format!("изменилось {:.2}% пикселей (порог {}%), средняя разница {:.1}{}", d.stats.changed_pct, c.threshold, d.stats.mean_delta, if d.stats.size_changed { ", размер другой" } else { "" }) };
                summary.push(format!("- {} / {name}: {what}", c.name));
            }
            sr.images.push(d);
        }
        if let Err(e) = before {
            sr.base_note = Some(format!("«до» не получилось — сравнения нет: {e}"));
        }
        run.checks.push(sr);
    }
    out.over = run.checks.iter().any(|c| c.images.iter().any(|i| i.over));
    run.status = if !fails.is_empty() {
        "fail"
    } else if out.over {
        "diff"
    } else if run.checks.iter().all(|c| c.skipped) {
        "skipped"
    } else {
        "ok"
    }
    .into();
    if !fails.is_empty() {
        out.fail = Some((
            format!("визуальная проверка: снимки не получились ({})", run.checks.iter().filter(|c| c.error.is_some()).map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")),
            format!("Визуальная проверка панели перед слиянием не прошла — снимки «после» не получились:\n\n{}\n\nПочини, проверь команду снимков сама (папка снимков — переменная VISUAL_OUT), закоммить и снова доведи работу до вердикта «ИТОГ».", fails.join("\n\n")),
        ));
    } else if out.over && cfg.fail_on_diff {
        out.fail = Some((
            "визуальная проверка: снимки отличаются от базы сверх порога".into(),
            format!("Снимки отличаются от базовой ветки сверх порога (у проекта включено «разница — возврат»):\n{}\n\nЕсли изменение не задумано — исправь; если задумано — объясни это в отчёте куратору.", summary.join("\n")),
        ));
    }
    if out.over {
        out.summary = format!(
            "Снимки интерфейса отличаются от базы ({}):\n{}\nК сообщению приложены картинки по порядку: «до», «после», карта разницы (красное — изменилось). Оцени, задумано ли изменение и не сломан ли интерфейс.",
            &sha[..sha.len().min(10)],
            summary.join("\n")
        );
    }
    let _ = std::fs::create_dir_all(&tdir);
    let _ = std::fs::write(tdir.join("run.json"), serde_json::to_string_pretty(&run).unwrap_or_default());
    out.run = Some(run);
    out
}

/// Строка в историю задачи.
pub fn line(o: &Outcome) -> Option<String> {
    let r = o.run.as_ref()?;
    let parts: Vec<String> = r
        .checks
        .iter()
        .map(|c| {
            if c.skipped {
                format!("{}: пропущена", c.name)
            } else if let Some(e) = &c.error {
                format!("{}: {e}", c.name)
            } else {
                let over = c.images.iter().filter(|i| i.over).count();
                format!("{}: снимков {}, сверх порога {over}{}", c.name, c.images.len(), if c.base_note.is_some() { " (без «до»)" } else { "" })
            }
        })
        .collect();
    Some(format!("снимки: {}", parts.join("; ")))
}

pub fn load_run(desk: &Desk, pid: &str, id: &str) -> Option<VisualRun> {
    std::fs::read_to_string(root(desk, pid).join("tasks").join(safe(id)).join("run.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

// ---------- подсказки ----------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub name: String,
    pub command: String,
    pub only_if: String,
    pub why: String,
}

/// Подсказки проверок снимков: `tools/screenshot.tscn` в Godot, Playwright в веб-репозиториях.
pub fn suggest(repo: &Path) -> Vec<Suggestion> {
    let mut dirs: Vec<(String, PathBuf)> = vec![(String::new(), repo.to_path_buf())];
    if let Ok(rd) = std::fs::read_dir(repo) {
        let mut subs: Vec<(String, PathBuf)> = rd.flatten().filter(|e| e.path().is_dir()).map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).filter(|(n, _)| !n.starts_with('.') && !matches!(n.as_str(), "node_modules" | "target" | "dist" | "build")).collect();
        subs.sort();
        dirs.extend(subs);
    }
    let mut out = Vec::new();
    for (rel, dir) in dirs {
        let cd = if rel.is_empty() { String::new() } else { format!("cd {rel} && ") };
        let at = if rel.is_empty() { "в корне".to_string() } else { format!("в {rel}/") };
        if dir.join("project.godot").exists() && dir.join("tools/screenshot.tscn").exists() {
            out.push(Suggestion {
                name: "снимок: меню".into(),
                command: format!("{cd}godot --headless --path . --import >/dev/null 2>&1; xvfb-run -a -s \"-screen 0 1600x900x24\" godot --rendering-driver opengl3 --path . res://tools/screenshot.tscn -- \"$VISUAL_OUT/menu.png\" menu 0"),
                only_if: if rel.is_empty() { "*.gd, *.tscn, *.gdshader, *.tres, assets/**".into() } else { format!("{rel}/**") },
                why: format!("tools/screenshot.tscn {at}: режимы — docs/tools.md (menu N, gallery, hero …); нужен xvfb-run"),
            });
        }
        let pkg = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let has_pw = pkg.as_ref().is_some_and(|p| ["dependencies", "devDependencies"].iter().any(|k| p[k].get("playwright").is_some() || p[k].get("@playwright/test").is_some()))
            || ["playwright.config.ts", "playwright.config.js", "playwright.config.mjs"].iter().any(|f| dir.join(f).exists());
        if has_pw {
            let runner = if dir.join("yarn.lock").exists() || repo.join("yarn.lock").exists() { "yarn playwright" } else { "npx playwright" };
            out.push(Suggestion {
                name: "снимки: Playwright".into(),
                command: format!("{cd}{runner} test --grep @visual"),
                only_if: if rel.is_empty() { "src/**, *.css, *.tsx".into() } else { format!("{rel}/**") },
                why: format!("Playwright {at}: тесты с @visual сохраняют page.screenshot в process.env.VISUAL_OUT"),
            });
        }
    }
    out
}

// ---------- HTTP ----------

/// `GET /api/p/:pid/board/tasks/:id/visual`
async fn route_task(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, String)>) -> Result<Response, ApiError> {
    let cfg = VisualConfig::for_project(&desk, &pid);
    Ok(Json(json!({ "configured": !cfg.checks.is_empty(), "run": load_run(&desk, &pid, &id) })).into_response())
}

/// `GET /api/p/:pid/board/visual/file?path=tasks/…/after/a.png` — снимок или карта разницы.
async fn route_file(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    let p = q.get("path").map(String::as_str).unwrap_or("");
    if p.is_empty() || p.starts_with('/') || p.split(['/', '\\']).any(|x| x == ".." || x.is_empty()) || !p.to_ascii_lowercase().ends_with(".png") {
        return Err(ApiError::new(400, "Некорректный путь снимка"));
    }
    let bytes = std::fs::read(root(&desk, &pid).join(p)).map_err(|_| ApiError::new(404, "Снимка нет"))?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-cache")], bytes).into_response())
}

/// `GET /api/p/:pid/board/visual/suggest`
async fn route_suggest(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let Some(ctx) = super::project_ctx(&desk.config(), &pid) else {
        return Ok(Json(json!({ "suggestions": [], "connected": false })).into_response());
    };
    let all: Vec<Suggestion> = ctx.repos.iter().flat_map(|(_, p)| suggest(Path::new(p))).collect();
    Ok(Json(json!({ "suggestions": all, "connected": true })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/tasks/{id}/visual", get(route_task))
        .route("/api/p/{pid}/board/visual/file", get(route_file))
        .route("/api/p/{pid}/board/visual/suggest", get(route_suggest))
}

/// Разница сверх порога, а ревью выключено: куратору снимки (владелец видит их на странице задачи).
pub async fn to_curator(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, o: &Outcome) {
    let text = format!("ворота: {} — ревью выключено, посмотри снимки (до/после — на странице задачи)", o.summary.lines().next().unwrap_or("снимки отличаются от базы"));
    super::session::curator_note_files(desk, &ctx.id, id, &text, false, &o.files.iter().take(4).cloned().collect::<Vec<_>>()).await;
}

#[cfg(test)]
#[path = "visual_tests.rs"]
mod tests;
