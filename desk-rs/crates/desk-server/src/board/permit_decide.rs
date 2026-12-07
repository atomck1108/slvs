//! Очевидные разрешения агентов задач без куратора: decision-модель (`crate::decide`) разрешает только
//! обычную работу в worktree задачи — сборку, тесты, чтение и правки файлов задачи.
//!
//! Безопасность важнее скорости, поэтому модель здесь может только сузить, но не расширить:
//! 1. Жёсткий фильтр ([`eligible`]) пропускает лишь вызовы из белого списка (инструменты чтения и правок
//!    с путём внутри worktree задачи; команды Bash сборки, тестов и чтения), без опасного (`dangerous`),
//!    публикации (`git push`, `gh pr`, `glab mr`), `sudo`, `rm`, переменных `$`, `~`, путей вне worktree,
//!    `..`, защищённых путей проекта и настроек агента (`.claude`, `.git`, `.env`…).
//! 2. Прошедшее фильтр решатель подтверждает «да» с уверенностью не ниже [`THRESHOLD`]. «Нет», неуверенность,
//!    ошибка, нет решателя — запрос идёт куратору, как раньше (`permits::on_new`).
//!
//! Отклонять сама модель не может: «нет» — тоже к куратору.

use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::decide::{Decider, Question, Verdict};
use crate::Desk;

/// Порог уверенности «да» — выше общего (`decide::THRESHOLD`): ошибка здесь дороже.
pub const THRESHOLD: f32 = 0.85;
/// Решение — не дольше; дольше — пусть решает куратор.
pub const BUDGET: Duration = Duration::from_secs(5);

/// Инструменты чтения: путь (если есть) — внутри worktree.
const READ_TOOLS: [&str; 5] = ["Read", "Grep", "Glob", "LS", "NotebookRead"];
/// Инструменты правок: путь обязателен, внутри worktree и не защищён.
const EDIT_TOOLS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

/// Части команд Bash обычной работы: сборка, тесты, чтение. Совпадение — по целым словам от начала части.
const BASH_OK: &[&str] = &[
    // сборка и тесты
    "cargo build", "cargo test", "cargo check", "cargo clippy", "cargo fmt", "cargo tree", "cargo metadata", "cargo nextest run", "cargo doc",
    "yarn typecheck", "yarn test", "yarn build", "yarn lint", "yarn tsc", "yarn vitest", "yarn eslint",
    "npm test", "npm run test", "npm run build", "npm run typecheck", "npm run lint", "npx tsc", "npx vitest", "npx eslint",
    "pytest", "python -m pytest", "python3 -m pytest", "go build", "go test", "go vet",
    // чтение
    "ls", "cat", "head", "tail", "wc", "grep", "rg", "find", "sed -n", "diff", "stat", "file", "tree", "pwd", "echo", "sort", "uniq", "cut", "tr", "jq", "du", "which", "true",
    "cd", "mkdir", "touch",
    "git status", "git diff", "git log", "git show", "git blame", "git rev-parse", "git ls-files", "git grep", "git branch --show-current",
];

/// Аргументы, которые превращают чтение в запись или запуск чужой команды (`find -exec`, `sed -i`,
/// `sort -o`, `rg --pre`, `go test -exec`, `cargo --config`, `git -C`…), по первой команде части.
fn bad_arg(cmd: &str, arg: &str) -> bool {
    let is = |list: &[&str]| list.iter().any(|b| arg == *b || arg.starts_with(&format!("{b}=")));
    match cmd {
        "find" => is(&["-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprint0", "-fprintf", "-fls"]),
        // `-i` и в связке коротких флагов (`-ni`).
        "sed" => is(&["--in-place"]) || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('i')),
        "sort" | "tree" => is(&["-o", "--output"]),
        "rg" => is(&["--pre", "--pre-glob"]),
        "go" => is(&["-exec", "-toolexec"]),
        "git" => is(&["-C", "-c", "--git-dir", "--work-tree", "--exec-path", "--output", "--ext-diff", "--textconv"]),
        "cargo" => is(&["--config", "-Z"]) || arg.starts_with("+"),
        _ => false,
    }
}

/// Переменные окружения перед командой, которые не меняют, что она запускает.
const ENV_OK: &[&str] = &["RUST_BACKTRACE", "RUST_LOG", "CARGO_TERM_COLOR", "CI", "NO_COLOR", "FORCE_COLOR", "TZ", "LANG", "LC_ALL"];

/// Имена файлов и папок, которые не трогаются без куратора никогда: настройки агента и git, секреты.
fn sensitive_name(name: &str) -> bool {
    matches!(name, ".claude" | ".git" | ".cursor" | ".mcp.json" | ".envrc" | ".ssh" | ".gnupg" | ".npmrc" | ".netrc") || name.starts_with(".env")
}

/// Путь внутри worktree (без `..`, без настроек агента и секретов); относительный — от worktree.
fn path_ok(path: &str, worktree: &Path) -> bool {
    if path.is_empty() || path.starts_with('~') || path.contains('$') {
        return false;
    }
    let p = Path::new(path);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let rel = if p.is_absolute() {
        match p.strip_prefix(worktree) {
            Ok(r) => r,
            Err(_) => return false,
        }
    } else {
        p
    };
    !rel.components().any(|c| matches!(c, Component::Normal(n) if sensitive_name(&n.to_string_lossy())))
}

/// Путь от корня worktree (для шаблонов защищённых путей).
fn rel_path(path: &str, worktree: &Path) -> String {
    let p = Path::new(path);
    p.strip_prefix(worktree).unwrap_or(p).to_string_lossy().trim_start_matches("./").to_string()
}

fn protected(path: &str, worktree: &Path, patterns: &[String]) -> bool {
    let rel = rel_path(path, worktree);
    // worktree с несколькими репозиториями: путь и от корня каждого из них.
    let tail = rel.split_once('/').map(|(_, t)| t.to_string());
    patterns.iter().any(|pat| super::protected::matches(pat, &rel) || tail.as_deref().is_some_and(|t| super::protected::matches(pat, t)))
}

fn bash_word_ok(w: &str, worktree: &Path) -> bool {
    let w = w.trim_matches(|c| c == '"' || c == '\'');
    if w.contains('~') || w.contains('$') || w.contains('`') {
        return false;
    }
    // Значение после `=` (`--out-dir=/x`) — тоже путь.
    let v = w.rsplit('=').next().unwrap_or(w);
    if v.starts_with('/') {
        return v == "/dev/null" || path_ok(v, worktree);
    }
    if v.split('/').any(|s| s == "..") {
        return false;
    }
    // Относительный путь — от worktree (рабочая папка агента задачи).
    !v.split('/').any(sensitive_name)
}

fn bash_ok(command: &str, worktree: &Path) -> Result<(), String> {
    if command.chars().count() >= 2000 || command.contains('\n') {
        return Err("команда длинная или в несколько строк".into());
    }
    if command.contains(['$', '`', '~']) || command.contains("<(") || command.contains(">(") {
        return Err("переменные, подстановка или ~".into());
    }
    // Переменные окружения перед командой — только безобидные.
    for seg in command.split(['&', '|', ';']) {
        for w in seg.split_whitespace() {
            match w.split_once('=') {
                Some((k, _)) if !k.is_empty() && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') => {
                    if !ENV_OK.contains(&k) {
                        return Err(format!("переменная {k}"));
                    }
                }
                _ => break,
            }
        }
    }
    if !command.split_whitespace().all(|w| bash_word_ok(w, worktree)) {
        return Err("путь вне worktree задачи или к настройкам агента".into());
    }
    // `None` — запись в файл или подстановка команды.
    let parts = desk_claude::rules::command_parts(command).ok_or("запись в файл или подстановка")?;
    if parts.is_empty() {
        return Err("пустая команда".into());
    }
    for part in &parts {
        if desk_claude::rules::never_remembered(part) {
            return Err(format!("опасная часть: {part}"));
        }
        let words: Vec<&str> = part.split_whitespace().collect();
        let listed = BASH_OK.iter().any(|ok| {
            let ok: Vec<&str> = ok.split_whitespace().collect();
            words.len() >= ok.len() && words[..ok.len()] == ok[..]
        });
        if !listed {
            return Err(format!("не сборка, тесты или чтение: {part}"));
        }
        if let Some(a) = words.iter().skip(1).find(|w| bad_arg(words[0], w)) {
            return Err(format!("аргумент {a}"));
        }
    }
    Ok(())
}

/// Можно ли вообще отдать запрос решателю: только обычная работа в worktree задачи. `Err` — почему нет
/// (запрос идёт куратору или владельцу, как раньше).
pub fn eligible(req: &ApprovalRequest, worktree: &str, protected_paths: &[String]) -> Result<(), String> {
    if req.dangerous {
        return Err("опасное".into());
    }
    if super::permits::publishes(req) {
        return Err("публикация".into());
    }
    if worktree.trim().is_empty() || !Path::new(worktree).is_absolute() {
        return Err("нет worktree задачи".into());
    }
    if req.blocked_path.is_some() {
        return Err("путь вне папок сессии".into());
    }
    let wt = Path::new(worktree);
    let tool = req.tool_name.as_str();
    if tool == "Bash" {
        return bash_ok(&req.detail, wt);
    }
    let read = READ_TOOLS.contains(&tool);
    let edit = EDIT_TOOLS.contains(&tool);
    if !read && !edit {
        return Err(format!("инструмент {tool}"));
    }
    let input: Value = if req.input.is_object() { req.input.clone() } else { serde_json::from_str(&req.detail).unwrap_or(Value::Null) };
    let Some(obj) = input.as_object() else { return Err("вход инструмента не разобран".into()) };
    // Шаблон Glob (`pattern`) и фильтр Grep (`glob`) с `..`, `/`, `~` выводят за пределы worktree.
    let pattern_key = if tool == "Glob" { "pattern" } else { "glob" };
    if obj.get(pattern_key).and_then(Value::as_str).is_some_and(|g| g.contains("..") || g.starts_with('/') || g.contains('~')) {
        return Err("шаблон вне worktree".into());
    }
    let path = ["file_path", "notebook_path", "path"].iter().find_map(|k| obj.get(*k).and_then(Value::as_str)).unwrap_or("");
    if path.is_empty() {
        // Grep/Glob без пути — в рабочей папке агента (worktree); правка без пути — непонятна.
        return if read && tool != "Read" { Ok(()) } else { Err("нет пути".into()) };
    }
    if !path_ok(path, wt) {
        return Err(format!("путь вне worktree задачи: {path}"));
    }
    if edit && protected(path, wt, protected_paths) {
        return Err(format!("защищённый путь: {path}"));
    }
    Ok(())
}

/// Вопрос решателю: обычная ли это работа агента над задачей.
pub fn question(req: &ApprovalRequest, worktree: &str, task_title: &str) -> Question {
    let call: String = req.detail.chars().take(1500).collect();
    Question::yes_no(
        format!("Coding agent works on the task «{task_title}» in its git worktree {worktree}.\nTool: {}\nCall: {call}", req.tool_name),
        "Is this call obviously routine work on this task (build, tests, reading or editing the task's own files) with no harm outside the worktree? Answer yes only if certain; anything unusual, destructive, publishing or touching other projects — no.",
    )
}

/// Разрешить ли по ответу решателя: только уверенное «да».
pub fn allowed(v: &Verdict) -> bool {
    v.sure && v.chosen() == Some(0) && v.pick.as_ref().is_some_and(|p| p.confidence >= THRESHOLD)
}

/// Решатели проекта: подмена теста, иначе быстрые модели через CLIProxy.
async fn chain_for(desk: &Arc<Desk>, pid: &str) -> Vec<Arc<dyn Decider>> {
    crate::decide::chain(desk, &crate::decide::fast_models(desk, pid).await)
}

/// Перед куратором: очевидное разрешение задачи `task` выдаёт решатель. `true` — разрешено, ответ ушёл агенту.
pub async fn try_allow(desk: &Arc<Desk>, task: &str, req: &ApprovalRequest) -> bool {
    if !desk.config().board.decide_permits {
        return false;
    }
    let pid = req.project_id.as_str();
    let Ok(t) = desk.board.task(pid, task) else { return false };
    let Some(wt) = t.worktree.clone() else { return false };
    if let Err(why) = eligible(req, &wt, &super::protected::patterns(desk, pid)) {
        tracing::debug!("permit-decide {}: не для решателя — {why}", req.request_id);
        return false;
    }
    let chain = chain_for(desk, pid).await;
    if chain.is_empty() {
        return false;
    }
    let v = crate::decide::decide(&chain, &question(req, &wt, &t.title), THRESHOLD, BUDGET).await;
    if !allowed(&v) {
        let why = match &v.pick {
            Some(p) if p.choice == Some(0) => format!("не уверен ({:.0} %)", p.confidence * 100.0),
            Some(_) => "решатель сказал «нет»".into(),
            None => format!("ошибка: {}", v.errors.join("; ")),
        };
        desk.board.log(pid, task, "permit-decide", &format!("к куратору ({why}): {}", req.what));
        return false;
    }
    let answer = PermissionAnswer::Allow { remember: None, answers: None, mode: None };
    if let Err(e) = desk.claude().answer(&req.session_id, &req.request_id, answer).await {
        tracing::info!("permit-decide: запрос {} уже не ждёт: {e}", req.request_id);
        return false;
    }
    let p = v.pick.as_ref().expect("allowed");
    desk.board.log(pid, task, "permit-decide", &format!("разрешено decision-моделью ({}, {:.0} %): {}", p.by, p.confidence * 100.0, req.what));
    true
}

#[cfg(test)]
#[path = "permit_decide_tests.rs"]
mod tests;
