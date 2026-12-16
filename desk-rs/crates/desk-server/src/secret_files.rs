//! Секретный файл через форму владельца (`request_secret_file`). Модель называет путь и поля, владелец
//! вводит значения в карточке «Ждут решения» (скрытые поля), файл пишет сервер. В модель уходит
//! только итог: записано / отклонено / ждёт, путь, имена полей и размер файла.
//!
//! Значения живут только в теле запроса сохранения и до конца записи: их нет ни в ответе инструмента,
//! ни в журнале доски, ни в уведомлениях и Telegram, ни в `DATA_DIR/secret_files.json` (там лежат
//! только ожидающие запросы — без ответов; по нему карточки поднимаются после перезапуска панели).
//!
//! Форматы: `env` (строки `KEY=value`: свои ключи обновляются или дописываются, остальные строки
//! остаются), `json` (плоский объект: свои ключи сливаются в существующий объект), `raw` (одно поле —
//! весь файл; существующий файл перезаписывается только с галочкой «перезаписать»). Пустое поле —
//! прежнее значение ключа остаётся (если было), иначе ключ пропускается. Права файла — 0600.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState, Remote};
use crate::approvals::{Approval, ApprovalKind, ApprovalState, Claim, DecideReply};
use crate::board::{Caller, Role};
use crate::Desk;

pub const TOOL: &str = "request_secret_file";

/// Ожидающие запросы (без значений): `{ "requests": [ … ] }`.
pub const FILE: &str = "secret_files.json";

/// Строка подсказки сессиям: секрет в файл — только этим инструментом.
pub const PROMPT_LINE: &str = "When a secret (API key, password, token, key file) must land in a file, call mcp__slvs__request_secret_file(path, fields): the owner types the values into a hidden form and the panel writes the file; never ask the owner to paste a secret into chat.";

/// Дольше этого вызов не ждёт владельца; дальше итог приходит сообщением.
const MAX_WAIT: u64 = 600;
const MAX_FIELDS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Env,
    Json,
    Raw,
}

impl Format {
    fn label(self) -> &'static str {
        match self {
            Format::Env => "env",
            Format::Json => "json",
            Format::Raw => "raw",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default)]
    pub multiline: bool,
}

/// Кто спросил: туда уходит итог, если вызов уже не ждёт.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Asker {
    Curator,
    Task { task: String },
    Chat,
}

/// Запрос владельцу (то, что хранится до ответа; значений здесь нет никогда).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub project_id: String,
    pub asker: Asker,
    /// Кто спросил словами: «куратор», «#12 «Сборка»», «чат проекта».
    pub origin: String,
    /// Абсолютный путь (symlink-и папок раскрыты).
    pub path: String,
    pub fields: Vec<Field>,
    pub format: Format,
    #[serde(default)]
    pub note: String,
    pub created_at: String,
}

impl Request {
    fn names(&self) -> Vec<String> {
        self.fields.iter().map(|f| f.name.clone()).collect()
    }
}

#[derive(Default)]
pub struct SecretFiles {
    pending: Mutex<Vec<Request>>,
    /// Вызовы инструмента, что ждут итог (id запроса → канал).
    waiters: Mutex<HashMap<String, tokio::sync::oneshot::Sender<Value>>>,
    seq: AtomicU64,
}

impl SecretFiles {
    pub fn pending(&self) -> Vec<Request> {
        self.pending.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<Request> {
        self.pending.lock().unwrap().iter().find(|r| r.id == id).cloned()
    }

    /// Забрать запрос (compare-and-set: второй ответ его уже не найдёт).
    fn take(&self, id: &str) -> Option<Request> {
        let mut p = self.pending.lock().unwrap();
        let i = p.iter().position(|r| r.id == id)?;
        Some(p.remove(i))
    }

    fn put_back(&self, r: Request) {
        self.pending.lock().unwrap().push(r);
    }

    fn save(&self, data_dir: &Path) {
        let body = json!({ "requests": *self.pending.lock().unwrap() });
        if let Err(e) = crate::util::write_atomic(&data_dir.join(FILE), serde_json::to_vec_pretty(&body).unwrap_or_default()) {
            tracing::warn!("{FILE} не записан: {e}");
        }
    }
}

// ---------- путь ----------

/// `.` и `..` — лексически (файла может ещё не быть).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Symlink-и раскрыты у самой длинной существующей части пути, остальное — как есть.
fn canonical(p: &Path) -> PathBuf {
    let mut existing = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&existing) {
            let mut out = c;
            for r in rest.iter().rev() {
                out.push(r);
            }
            return out;
        }
        match (existing.parent().map(Path::to_path_buf), existing.file_name().map(|n| n.to_os_string())) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Рабочая папка того, кто спросил: worktree задачи (или её репозиторий), иначе папка проекта.
fn base_dir(desk: &Desk, caller: &Caller) -> Option<PathBuf> {
    if let Role::Task(id) = &caller.role {
        if let Ok(t) = desk.board.task(&caller.project, id) {
            if let Some(d) = t.worktree.or(t.repo).filter(|d| !d.trim().is_empty()) {
                return Some(PathBuf::from(d));
            }
        }
    }
    desk.config().project(&caller.project).map(|p| PathBuf::from(&p.claude.cwd)).filter(|p| !p.as_os_str().is_empty())
}

/// Путь из аргумента: `~` — домашняя папка, относительный — от рабочей папки вызывающего.
pub fn resolve(desk: &Desk, caller: &Caller, raw: &str) -> anyhow::Result<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("Нужен path — куда записать файл");
    }
    if raw.ends_with('/') || raw.ends_with('\\') {
        bail!("path — файл, а не папка: {raw}");
    }
    let home = desk.env.home();
    if raw == "~" {
        bail!("path — файл, а не домашняя папка");
    }
    let p = if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            p
        } else {
            base_dir(desk, caller).ok_or_else(|| anyhow!("Относительный путь не от чего считать: у проекта нет папки, дайте абсолютный"))?.join(p)
        }
    };
    let target = canonical(&normalize(&p));
    check_path(desk, &target)?;
    Ok(target)
}

/// Внутренности панели (`DATA_DIR`, `~/.config/slvs`) — отказ; worktree задач там же — можно.
fn check_path(desk: &Desk, target: &Path) -> anyhow::Result<()> {
    for root in [desk.paths.data_dir.clone(), desk.env.home().join(".config").join("slvs")] {
        let root = canonical(&normalize(&root));
        if target.starts_with(&root) && !target.starts_with(root.join("worktrees")) {
            bail!("Путь {} — во внутренностях панели ({}): туда секреты не пишутся", target.display(), root.display());
        }
    }
    if target.is_dir() {
        bail!("{} — папка, нужен путь к файлу", target.display());
    }
    if target.file_name().is_none() {
        bail!("Нужен путь к файлу");
    }
    Ok(())
}

fn outside_home(desk: &Desk, target: &Path) -> bool {
    !target.starts_with(canonical(&desk.env.home()))
}

// ---------- git ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInfo {
    /// Внутри рабочего дерева git.
    pub in_repo: bool,
    /// `git check-ignore` его игнорирует.
    pub ignored: bool,
    /// Файл уже под git: игнор не поможет.
    pub tracked: bool,
    #[serde(skip)]
    top: PathBuf,
    #[serde(skip)]
    rel: String,
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = desk_claude::command::std_command("git").current_dir(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    desk_claude::command::std_command("git").current_dir(dir).args(args).output().is_ok_and(|o| o.status.success())
}

pub fn git_info(target: &Path) -> GitInfo {
    let mut dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
    while !dir.is_dir() {
        match dir.parent() {
            Some(p) => dir = p.to_path_buf(),
            None => return GitInfo::default(),
        }
    }
    let Some(top) = git_out(&dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from) else { return GitInfo::default() };
    let top = canonical(&top);
    let Ok(rel) = target.strip_prefix(&top) else { return GitInfo::default() };
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.is_empty() || rel == ".git" || rel.starts_with(".git/") {
        return GitInfo::default();
    }
    GitInfo {
        in_repo: true,
        ignored: git_ok(&top, &["check-ignore", "-q", "--", &rel]),
        tracked: git_ok(&top, &["ls-files", "--error-unmatch", "--", &rel]),
        top,
        rel,
    }
}

/// Дописать путь в `.git/info/exclude` (для worktree — общий файл репозитория). `true` — добавлен.
fn add_exclude(g: &GitInfo) -> anyhow::Result<bool> {
    let p = git_out(&g.top, &["rev-parse", "--git-path", "info/exclude"]).ok_or_else(|| anyhow!("git rev-parse --git-path не ответил"))?;
    let file = if Path::new(&p).is_absolute() { PathBuf::from(p) } else { g.top.join(p) };
    let entry = format!("/{}", g.rel);
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    if old.lines().any(|l| l.trim() == entry) {
        return Ok(false);
    }
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let sep = if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
    std::fs::write(&file, format!("{old}{sep}{entry}\n"))?;
    Ok(true)
}

// ---------- содержимое ----------

/// Что стало с ключами (только имена).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub written: Vec<String>,
    /// Пустое поле, ключ в файле был — значение прежнее.
    pub kept: Vec<String>,
    /// Пустое поле, ключа в файле не было — не записан.
    pub skipped: Vec<String>,
}

fn env_key_ok(k: &str) -> bool {
    let mut c = k.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_') && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Значение для `.env`: простое — как есть, без `'` и переводов строк — в одинарных кавычках
/// (буквально), остальное — в двойных с экранированием (`\n`, `\"`, `\\`, `\$`).
pub fn env_value(v: &str) -> String {
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:@+,".contains(c)) {
        return v.to_string();
    }
    if !v.contains(['\'', '\n', '\r']) {
        return format!("'{v}'");
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Ключ строки `.env` (`KEY=…` или `export KEY=…`) и значение после `=`.
fn env_line(line: &str) -> Option<(&str, &str)> {
    let s = line.trim_start();
    if s.starts_with('#') {
        return None;
    }
    let s = s.strip_prefix("export ").map(str::trim_start).unwrap_or(s);
    let (k, v) = s.split_once('=')?;
    let k = k.trim_end();
    env_key_ok(k).then_some((k, v))
}

/// Значение в кавычках не закрыто на этой строке (многострочное): какой кавычкой.
fn open_quote(v: &str) -> Option<char> {
    let v = v.trim_start();
    let q = v.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    (!closes(&v[1..], q)).then_some(q)
}

fn closes(s: &str, q: char) -> bool {
    let mut esc = false;
    for c in s.chars() {
        if q == '"' && c == '\\' && !esc {
            esc = true;
            continue;
        }
        if c == q && !esc {
            return true;
        }
        esc = false;
    }
    false
}

/// Слить значения в `.env`: свои ключи — заменить (первое вхождение, повторы убрать) или дописать в
/// конец; чужие строки и комментарии — как были.
pub fn render_env(existing: &str, fields: &[Field], values: &HashMap<String, String>) -> (String, Outcome) {
    let value = |name: &str| values.get(name).map(String::as_str).filter(|v| !v.is_empty());
    let mut out: Vec<String> = Vec::new();
    let mut present: Vec<String> = Vec::new();
    let mut lines = existing.lines();
    while let Some(line) = lines.next() {
        let Some((key, rest)) = env_line(line) else {
            out.push(line.to_string());
            continue;
        };
        let ours = fields.iter().any(|f| f.name == key);
        let Some(new) = value(key).filter(|_| ours) else {
            if ours && !present.iter().any(|p| p == key) {
                present.push(key.to_string());
            }
            out.push(line.to_string());
            // Многострочное чужое (или оставленное) значение — его строки как есть.
            if let Some(q) = open_quote(rest) {
                for more in lines.by_ref() {
                    out.push(more.to_string());
                    if closes(more, q) {
                        break;
                    }
                }
            }
            continue;
        };
        // Старое многострочное значение — пропустить его строки.
        if let Some(q) = open_quote(rest) {
            for more in lines.by_ref() {
                if closes(more, q) {
                    break;
                }
            }
        }
        if present.iter().any(|p| p == key) {
            continue;
        }
        present.push(key.to_string());
        let export = if line.trim_start().starts_with("export ") { "export " } else { "" };
        out.push(format!("{export}{key}={}", env_value(new)));
    }
    let mut o = Outcome::default();
    for f in fields {
        match (value(&f.name), present.contains(&f.name)) {
            (Some(v), false) => {
                out.push(format!("{}={}", f.name, env_value(v)));
                o.written.push(f.name.clone());
            }
            (Some(_), true) => o.written.push(f.name.clone()),
            (None, true) => o.kept.push(f.name.clone()),
            (None, false) => o.skipped.push(f.name.clone()),
        }
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    (text, o)
}

/// Слить значения в JSON-объект (строками); чужие ключи — как были, порядок сохранён.
pub fn render_json(existing: &str, fields: &[Field], values: &HashMap<String, String>) -> anyhow::Result<(String, Outcome)> {
    let mut obj = if existing.trim().is_empty() {
        serde_json::Map::new()
    } else {
        match serde_json::from_str::<Value>(existing) {
            Ok(Value::Object(m)) => m,
            Ok(_) => bail!("Файл уже есть и это не JSON-объект — слить ключи некуда"),
            Err(e) => bail!("Файл уже есть и это не JSON ({e}) — слить ключи некуда"),
        }
    };
    let mut o = Outcome::default();
    for f in fields {
        match values.get(&f.name).filter(|v| !v.is_empty()) {
            Some(v) => {
                obj.insert(f.name.clone(), Value::String(v.clone()));
                o.written.push(f.name.clone());
            }
            None if obj.contains_key(&f.name) => o.kept.push(f.name.clone()),
            None => o.skipped.push(f.name.clone()),
        }
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(obj))?;
    text.push('\n');
    Ok((text, o))
}

/// Записать атомарно с правами 0600 (временный файл рядом и rename).
fn write_private(target: &Path, body: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let dir = target.parent().ok_or_else(|| anyhow!("Нет папки у {}", target.display()))?;
    std::fs::create_dir_all(dir)?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.slvs-{}-{}", std::process::id(), crate::util::now_millis()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> anyhow::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, target)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Галочки карточки.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOpts {
    /// `raw`: перезаписать существующий файл.
    #[serde(default)]
    pub overwrite: bool,
    /// Путь в git без игнора: дописать в `.git/info/exclude`.
    #[serde(default)]
    pub exclude: bool,
    /// Путь вне домашней папки: владелец подтвердил.
    #[serde(default)]
    pub outside_home: bool,
}

/// Собрать и записать файл. Значения потребляются здесь и дальше не живут.
fn write_file(req: &Request, values: HashMap<String, String>, opts: SaveOpts) -> anyhow::Result<(Outcome, usize, bool)> {
    let target = PathBuf::from(&req.path);
    if target.is_dir() {
        bail!("{} — папка", target.display());
    }
    let exists = target.exists();
    let existing = || -> anyhow::Result<String> {
        if !exists {
            return Ok(String::new());
        }
        std::fs::read_to_string(&target).map_err(|e| anyhow!("Не прочитать {}: {e}", target.display()))
    };
    let (text, outcome) = match req.format {
        Format::Env => render_env(&existing()?, &req.fields, &values),
        Format::Json => render_json(&existing()?, &req.fields, &values)?,
        Format::Raw => {
            let f = req.fields.first().ok_or_else(|| anyhow!("Нет поля"))?;
            let v = values.get(&f.name).filter(|v| !v.is_empty()).ok_or_else(|| anyhow!("Пустое значение — нечего записать"))?;
            if exists && !opts.overwrite {
                bail!("Файл уже есть: отметьте «перезаписать», чтобы заменить его");
            }
            (v.clone(), Outcome { written: vec![f.name.clone()], ..Outcome::default() })
        }
    };
    drop(values);
    if outcome.written.is_empty() {
        bail!("Все поля пустые — нечего записать");
    }
    let bytes = text.len();
    write_private(&target, text.as_bytes())?;
    drop(text);
    let g = git_info(&target);
    let excluded = if opts.exclude && g.in_repo && !g.ignored { add_exclude(&g)? } else { false };
    Ok((outcome, bytes, excluded))
}

// ---------- запрос, карточка, итог ----------

fn fields_arg(a: &Value) -> anyhow::Result<Vec<Field>> {
    let list = a.get("fields").and_then(Value::as_array).ok_or_else(|| anyhow!("Нужен fields — список полей"))?;
    let mut out: Vec<Field> = Vec::new();
    for v in list {
        let f = match v {
            Value::String(s) => Field { name: s.trim().to_string(), label: None, hint: None, multiline: false },
            Value::Object(_) => serde_json::from_value::<Field>(v.clone()).map_err(|_| anyhow!("Поле: {{name, label?, hint?, multiline?}}"))?,
            _ => bail!("Поле — строка-имя или {{name, label?, hint?, multiline?}}"),
        };
        let name = f.name.trim().to_string();
        if name.is_empty() || name.chars().count() > 128 {
            bail!("Имя поля — от 1 до 128 знаков");
        }
        if out.iter().any(|x| x.name == name) {
            bail!("Поле {name} повторяется");
        }
        let clip = |s: Option<String>| s.map(|s| crate::board::store::clip(s.trim(), 300)).filter(|s| !s.is_empty());
        out.push(Field { name, label: clip(f.label), hint: clip(f.hint), multiline: f.multiline });
    }
    if out.is_empty() {
        bail!("fields пуст — нужно хотя бы одно поле");
    }
    if out.len() > MAX_FIELDS {
        bail!("Не больше {MAX_FIELDS} полей за раз");
    }
    Ok(out)
}

fn format_arg(a: &Value, fields: &[Field]) -> anyhow::Result<Format> {
    let f = match a.get("format").and_then(Value::as_str).map(|s| s.trim().to_lowercase()).as_deref() {
        Some("env") => Format::Env,
        Some("json") => Format::Json,
        Some("raw") => Format::Raw,
        None | Some("") => {
            let single = fields.len() == 1;
            if single && (!env_key_ok(&fields[0].name) || fields[0].name == "content") {
                Format::Raw
            } else {
                Format::Env
            }
        }
        Some(other) => bail!("format: env, json или raw (не {other})"),
    };
    match f {
        Format::Env => {
            if let Some(bad) = fields.iter().find(|x| !env_key_ok(&x.name)) {
                bail!("env: имя {} не годится для KEY=value (буквы, цифры, _; не с цифры)", bad.name);
            }
        }
        Format::Raw if fields.len() != 1 => bail!("raw — ровно одно поле (всё содержимое файла); несколько ключей — env или json"),
        _ => {}
    }
    Ok(f)
}

fn origin(desk: &Desk, caller: &Caller) -> (Asker, String) {
    match &caller.role {
        Role::Curator => (Asker::Curator, "куратор".into()),
        Role::Chat => (Asker::Chat, "чат проекта".into()),
        Role::Task(id) => {
            let label = desk.board.task(&caller.project, id).map(|t| format!("#{} «{}»", t.number, crate::board::store::clip(t.title.trim(), 60))).unwrap_or_else(|_| format!("задача {id}"));
            (Asker::Task { task: id.clone() }, label)
        }
    }
}

fn summary(r: &Request) -> String {
    let mut s = format!("{}\nПоля: {}", r.path, r.names().join(", "));
    if !r.note.is_empty() {
        s.push('\n');
        s.push_str(&r.note);
    }
    s
}

/// Карточка «Ждут решения» (`push` — с уведомлением; после перезапуска — без).
fn card(desk: &Arc<Desk>, r: &Request, push: bool) {
    let project_name = crate::board::budget::project_name(desk, &r.project_id);
    let req = crate::claude_api::ApprovalRequest {
        request_id: r.id.clone(),
        session_id: String::new(),
        project_id: r.project_id.clone(),
        task_key: match &r.asker {
            Asker::Task { task } => Some(task.clone()),
            _ => None,
        },
        session_title: format!("Просит {}", r.origin),
        tool_name: "Секретный файл".into(),
        what: summary(r),
        url: format!("#/p/{}?secret={}", r.project_id, r.id),
        tag: format!("secret:{}", r.id),
        model: None,
        dangerous: false,
        detail: String::new(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, project_name);
    a.kind = ApprovalKind::Secret;
    a.url = req.url.clone();
    a.agent = String::new();
    if let Some(a) = desk.approvals.add(a) {
        if push {
            let d = desk.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { d.push.send_json(&crate::approvals::push_new_payload(&a), None).await });
            }
        }
    }
}

/// Инструмент `request_secret_file`: карточка владельцу; ждёт итог `wait_secs` (по умолчанию: агент
/// задачи и чат — 600 с, куратор — не ждёт), иначе итог приходит сообщением.
pub async fn request(desk: &Arc<Desk>, caller: &Caller, a: &Value) -> anyhow::Result<Value> {
    let pid = caller.project.clone();
    let fields = fields_arg(a)?;
    let format = format_arg(a, &fields)?;
    let target = resolve(desk, caller, a.get("path").and_then(Value::as_str).unwrap_or(""))?;
    let note = a.get("note").and_then(Value::as_str).map(|s| crate::board::store::clip(s.trim(), 1000)).unwrap_or_default();
    let (asker, origin) = origin(desk, caller);
    let path = target.to_string_lossy().into_owned();
    let sf = &desk.secret_files;
    // Тот же путь от того же — одна карточка: запрос обновляется, новой не будет.
    let existing = {
        let mut p = sf.pending.lock().unwrap();
        p.iter_mut().find(|r| r.project_id == pid && r.asker == asker && r.path == path).map(|r| {
            r.fields = fields.clone();
            r.format = format;
            r.note = note.clone();
            r.clone()
        })
    };
    let req = match existing {
        Some(r) => r,
        None => {
            let r = Request {
                id: format!("secret-{}-{}", crate::util::now_millis(), sf.seq.fetch_add(1, Ordering::SeqCst)),
                project_id: pid.clone(),
                asker: asker.clone(),
                origin,
                path: path.clone(),
                fields,
                format,
                note,
                created_at: crate::board::store::now(),
            };
            sf.pending.lock().unwrap().push(r.clone());
            card(desk, &r, true);
            r
        }
    };
    sf.save(&desk.paths.data_dir);
    if let Asker::Task { task } = &asker {
        desk.board.log(&pid, task, "secret", &format!("запрошен секретный файл {} (поля: {})", req.path, req.names().join(", ")));
    }
    let default_wait = if matches!(asker, Asker::Curator) { 0 } else { MAX_WAIT };
    let wait = a.get("wait_secs").and_then(Value::as_u64).unwrap_or(default_wait).min(MAX_WAIT);
    let pending = |why: &str| {
        json!({
            "status": "pending",
            "id": req.id,
            "path": req.path,
            "format": req.format.label(),
            "fields": req.names(),
            "note": why,
        })
    };
    let later = match asker {
        Asker::Chat => "The owner has not answered yet; the result is not delivered to this chat — ask the owner when it is done. Do not poll.",
        _ => "Waiting for the owner; the result (status, path, field names, size — never values) arrives as a message between turns. Do not poll.",
    };
    if wait == 0 {
        return Ok(pending(later));
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    sf.waiters.lock().unwrap().insert(req.id.clone(), tx);
    match tokio::time::timeout(Duration::from_secs(wait), rx).await {
        Ok(Ok(v)) => Ok(v),
        _ => {
            sf.waiters.lock().unwrap().remove(&req.id);
            Ok(pending(later))
        }
    }
}

/// Итог тому, кто спросил: в ждущий вызов, иначе сообщением (агенту задачи, куратору).
async fn deliver(desk: &Arc<Desk>, r: &Request, result: Value) {
    let waiter = desk.secret_files.waiters.lock().unwrap().remove(&r.id);
    let result = match waiter {
        Some(tx) => match tx.send(result) {
            Ok(()) => return,
            Err(v) => v,
        },
        None => result,
    };
    let text = format!("request_secret_file result: {result}");
    match &r.asker {
        Asker::Task { task } => {
            if let Err(e) = crate::board::engine::send_to_task(desk, &r.project_id, task, &text, &[], "панель").await {
                tracing::warn!("итог секретного файла задаче {task}: {e:#}");
            }
        }
        Asker::Curator => crate::board::session::post_curator(desk, &r.project_id, &text, true).await,
        Asker::Chat => {}
    }
}

fn resolved(desk: &Arc<Desk>, id: &str, state: ApprovalState, by: &str) {
    if let Claim::Won(a) = desk.approvals.resolve(id, state, by) {
        crate::approvals::push_resolved(desk, a);
    }
}

/// «Сохранить»: записать файл. Ошибка — карточка ждёт дальше (владелец поправит и нажмёт снова).
pub async fn save(desk: &Arc<Desk>, id: &str, values: HashMap<String, String>, opts: SaveOpts, by: &str) -> anyhow::Result<Value> {
    let sf = &desk.secret_files;
    let req = sf.take(id).ok_or_else(|| anyhow!("Запроса нет: уже решён или отозван"))?;
    if let Err(e) = check_path(desk, Path::new(&req.path)) {
        sf.put_back(req);
        return Err(e);
    }
    if outside_home(desk, Path::new(&req.path)) && !opts.outside_home {
        sf.put_back(req);
        bail!("Путь вне домашней папки: подтвердите галочкой");
    }
    let r2 = req.clone();
    let res = tokio::task::spawn_blocking(move || write_file(&r2, values, opts)).await.map_err(|e| anyhow!("{e}"))?;
    let (outcome, bytes, excluded) = match res {
        Ok(x) => x,
        Err(e) => {
            sf.put_back(req);
            return Err(e);
        }
    };
    sf.save(&desk.paths.data_dir);
    resolved(desk, id, ApprovalState::Allowed, by);
    let result = json!({
        "status": "written",
        "path": req.path,
        "format": req.format.label(),
        "fields": req.names(),
        "written": outcome.written,
        "kept": outcome.kept,
        "skipped": outcome.skipped,
        "bytes": bytes,
        "excluded": excluded,
    });
    if let Asker::Task { task } = &req.asker {
        desk.board.log(
            &req.project_id,
            task,
            "secret",
            &format!("секретный файл записан владельцем: {} ({} байт; записаны: {})", req.path, bytes, outcome.written.join(", ")),
        );
    }
    deliver(desk, &req, result.clone()).await;
    Ok(result)
}

/// «Отклонить»: файл не создаётся, спросившему — отказ.
pub async fn decline(desk: &Arc<Desk>, id: &str, by: &str) -> Option<DecideReply> {
    let a = desk.approvals.get(id)?;
    let Some(req) = desk.secret_files.take(id) else {
        if a.state == ApprovalState::Pending {
            let _ = desk.approvals.resolve(id, ApprovalState::Expired, by);
        }
        return desk.approvals.get(id).map(|a| a.reply_of(true));
    };
    desk.secret_files.save(&desk.paths.data_dir);
    resolved(desk, id, ApprovalState::Denied, by);
    if let Asker::Task { task } = &req.asker {
        desk.board.log(&req.project_id, task, "secret", &format!("владелец отклонил секретный файл {}", req.path));
    }
    let result = json!({ "status": "declined", "path": req.path, "format": req.format.label(), "fields": req.names(), "note": "The owner declined; no file was written." });
    deliver(desk, &req, result).await;
    desk.approvals.get(id).map(|a| a.reply_of(false))
}

/// После перезапуска панели: ожидающие запросы — снова карточками (без push).
pub fn restore(desk: &Arc<Desk>) {
    let list: Vec<Request> = std::fs::read_to_string(desk.paths.data_dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| serde_json::from_value(v["requests"].clone()).ok())
        .unwrap_or_default();
    for r in &list {
        card(desk, r, false);
    }
    *desk.secret_files.pending.lock().unwrap() = list;
}

/// Описание инструмента (куратор, агенты задач, чат проекта).
pub fn tool() -> Value {
    json!({
        "name": TOOL,
        "description": "Have the owner put secrets into a file without them passing through you: the owner gets a form (hidden inputs) for the given path and fields, the panel writes the file (mode 0600). One call = one form = one file, any number of keys. Returns only status (written / declined / pending), path, field names (written / kept / skipped) and byte count — never the values. Formats: env (KEY=value lines; given keys updated or appended, other lines kept), json (flat object; given keys merged into the existing object), raw (one field = whole file content, e.g. a JSON key file). An empty input keeps the existing value. Paths inside the panel data dir are refused.",
        "inputSchema": { "type": "object", "properties": {
            "path": { "type": "string", "description": "target file: absolute, ~/…, or relative to your working folder" },
            "fields": { "type": "array", "description": "fields: names (\"OPENAI_API_KEY\") or {name, label?, hint?, multiline?}", "items": {} },
            "format": { "type": "string", "description": "env (default for several fields or KEY-like names) | json | raw (single field, default for a field named content)" },
            "note": { "type": "string", "description": "why it is needed (shown to the owner)" },
            "wait_secs": { "type": "integer", "description": "seconds to wait here for the owner (max 600; default 600 for task agents and chats, 0 for the curator); after that the result comes as a message" }
        }, "required": ["path", "fields"] }
    })
}

// ---------- маршруты ----------

/// `GET /api/secret-files/:id` — запрос и предупреждения на сейчас (файл есть, git, вне дома).
async fn route_get(State(desk): State<AppState>, UrlPath(id): UrlPath<String>) -> Result<Response, ApiError> {
    let r = desk.secret_files.get(&id).ok_or_else(|| ApiError::new(404, "Запроса нет: уже решён или отозван"))?;
    let path = PathBuf::from(&r.path);
    let p2 = path.clone();
    let git = tokio::task::spawn_blocking(move || git_info(&p2)).await.unwrap_or_default();
    let project_name = crate::board::budget::project_name(&desk, &r.project_id);
    Ok(Json(json!({
        "request": r,
        "projectName": project_name,
        "exists": path.is_file(),
        "outsideHome": outside_home(&desk, &path),
        "git": git,
    }))
    .into_response())
}

/// Тело «Сохранить». Без `Debug`: значения не должны попасть ни в какой вывод.
#[derive(Deserialize)]
struct SaveBody {
    #[serde(default)]
    values: HashMap<String, String>,
    #[serde(flatten)]
    opts: SaveOpts,
    #[serde(default)]
    by: Option<String>,
}

fn by_of(remote: bool, by: Option<&str>) -> String {
    if remote {
        "phone".into()
    } else {
        by.filter(|x| matches!(*x, "pc" | "phone" | "ui")).unwrap_or("ui").into()
    }
}

/// `POST /api/secret-files/:id/save {values, overwrite?, exclude?, outsideHome?}`.
async fn route_save(State(desk): State<AppState>, Extension(remote): Extension<Remote>, UrlPath(id): UrlPath<String>, body: Bytes) -> Result<Response, ApiError> {
    // Ошибку разбора не показывать: serde цитирует кусок тела, а там значения.
    let b: SaveBody = serde_json::from_slice(&body).map_err(|_| ApiError::new(400, "Некорректный JSON: нужно {values: {имя: значение}, overwrite?, exclude?, outsideHome?}"))?;
    drop(body);
    let by = by_of(remote.0, b.by.as_deref());
    let v = save(&desk, &id, b.values, b.opts, &by).await.map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    Ok(Json(v).into_response())
}

/// `POST /api/secret-files/:id/decline`.
async fn route_decline(State(desk): State<AppState>, Extension(remote): Extension<Remote>, UrlPath(id): UrlPath<String>) -> Result<Response, ApiError> {
    let by = by_of(remote.0, None);
    let r = decline(&desk, &id, &by).await.ok_or_else(|| ApiError::new(404, "Запроса нет"))?;
    Ok(Json(r).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/secret-files/{id}", get(route_get))
        .route("/api/secret-files/{id}/save", post(route_save))
        .route("/api/secret-files/{id}/decline", post(route_decline))
}

#[cfg(test)]
mod tests;
