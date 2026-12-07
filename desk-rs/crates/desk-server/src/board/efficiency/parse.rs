//! Разбор транскрипта Claude Code (jsonl) в ответы модели и их вызовы инструментов.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use serde_json::Value;

/// Инструменты-чтения: их можно отправлять вместе.
const READ_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "NotebookRead", "WebFetch", "WebSearch"];
/// Правки файлов: после них повтор чтения или проверки — нормальный цикл.
const EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
/// Простые команды shell, которые только читают.
const TRIVIAL_CMDS: &[&str] = &[
    "ls", "cat", "head", "tail", "grep", "egrep", "rg", "find", "wc", "pwd", "tree", "stat", "file", "du", "df", "which", "echo", "sed", "awk",
    "sort", "uniq", "cut", "diff", "cd", "basename", "dirname", "realpath", "readlink", "jq", "less", "nl", "tr", "true",
];
/// Подкоманды git, которые только читают.
const GIT_READ: &[&str] = &["status", "log", "diff", "show", "branch", "rev-parse", "ls-files", "blame", "grep", "remote", "describe", "shortlog", "worktree"];

/// Вызов инструмента в ответе модели.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// Хэш ключа вызова (`loop_guard::tool_key`).
    pub key: u64,
    /// Коротко, что за вызов (для примеров).
    pub label: String,
    /// Только читает: можно отправить вместе с другими.
    pub read_only: bool,
    /// Простая команда shell (подмножество `read_only`).
    pub trivial_bash: bool,
    /// Может менять файлы (правка, `sed -i`, скрипт, форматтер): сбрасывает поиск повторов.
    pub edit: bool,
    /// Запускает что-то, не меняя исходников (сборка, тесты): сбрасывает повторы команд shell, но не чтений.
    pub runs: bool,
    /// Read без offset/limit.
    pub whole_file: bool,
    /// Повтор не считается (опрос: `sleep`).
    pub poll: bool,
    pub result_chars: usize,
}

/// Ответ модели (одно сообщение API): его вызовы и токены.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Response {
    pub msg_id: String,
    pub ts: String,
    pub model: String,
    pub calls: Vec<Call>,
    /// Вход + кэш (чтение и запись) + выход: во сколько обошёлся ход.
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Перед ответом — новое сообщение (владельца, панели), а не результаты инструментов.
    pub turn_start: bool,
    /// Перед ответом контекст сжали.
    pub after_compact: bool,
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

pub(super) fn short(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n {
        format!("{}…", one.chars().take(n).collect::<String>())
    } else {
        one
    }
}

/// Команда shell только читает: каждая часть (`&&`, `;`, `|`) — простая команда или чтение git.
pub fn trivial_command(cmd: &str) -> bool {
    if cmd.trim().is_empty() || desk_claude::loop_guard::writes_files(cmd) || cmd.contains("$(") || cmd.contains('`') {
        return false;
    }
    cmd.split(['\n', ';', '|', '&']).map(str::trim).filter(|p| !p.is_empty()).all(|part| {
        let mut words = part.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-'));
        let Some(first) = words.next() else { return true };
        let first = first.rsplit('/').next().unwrap_or(first);
        match first {
            "git" => {
                let sub = words.find(|w| !w.starts_with('-'));
                sub.is_some_and(|s| GIT_READ.contains(&s))
            }
            "sed" => !part.split_whitespace().any(|w| w.starts_with("-i")),
            "find" => !part.contains("-delete") && !part.contains("-exec"),
            "2>/dev/null" | "2>&1" => true,
            _ => TRIVIAL_CMDS.contains(&first),
        }
    })
}

/// Команда shell может менять файлы: запись (`loop_guard::writes_files`), скрипт на интерпретаторе,
/// форматтер, git с изменениями.
pub fn may_edit(cmd: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"\b(python3?|node|perl|ruby|bash|sh|zsh|deno|bun)\b|\bfmt\b|prettier|--fix\b|\brm\s|\bmkdir\b|\btouch\b|\bln\s|\bchmod\b|\bgit\s+(add|commit|rm|mv|clean|worktree\s+add|fetch|init)\b|\b(npm|yarn|pnpm)\s+(install|add|run\s+(fix|format|lint:fix))\b|\bunzip\b|\btar\s+-?x")
            .expect("regex")
    });
    desk_claude::loop_guard::writes_files(cmd) || re.is_match(cmd)
}

fn call_of(block: &Value) -> Call {
    let name = block["name"].as_str().unwrap_or("").to_string();
    let input = &block["input"];
    let cmd = input["command"].as_str();
    let (read_only, trivial, edit, poll) = match (name.as_str(), cmd) {
        ("Bash", Some(c)) => {
            let t = trivial_command(c);
            let e = !t && may_edit(c);
            (t, t, e, c.contains("sleep "))
        }
        (n, _) if READ_TOOLS.contains(&n) => (true, false, false, false),
        (n, _) if EDIT_TOOLS.contains(&n) => (false, false, true, false),
        _ => (false, false, false, false),
    };
    let label = match name.as_str() {
        "Bash" => short(cmd.unwrap_or(""), 80),
        "Read" => format!("Read {}", input["file_path"].as_str().unwrap_or("")),
        "Grep" => format!("Grep {}", short(input["pattern"].as_str().unwrap_or(""), 60)),
        "Glob" => format!("Glob {}", short(input["pattern"].as_str().unwrap_or(""), 60)),
        "Skill" => format!("Skill {}", input["skill"].as_str().unwrap_or("").trim()),
        n => n.to_string(),
    };
    Call {
        runs: name == "Bash" && !trivial && !edit,
        id: block["id"].as_str().unwrap_or("").to_string(),
        key: hash(&desk_claude::loop_guard::tool_key(&name, input)),
        whole_file: name == "Read" && input.get("offset").is_none_or(Value::is_null) && input.get("limit").is_none_or(Value::is_null),
        name,
        label,
        read_only,
        trivial_bash: trivial,
        edit,
        poll,
        result_chars: 0,
    }
}

fn result_chars(content: &Value) -> usize {
    match content {
        Value::String(s) => s.chars().count(),
        Value::Array(a) => a.iter().map(|b| b["text"].as_str().map_or(0, |t| t.chars().count())).sum(),
        _ => 0,
    }
}

/// Ответы модели из текста транскрипта (jsonl). Ветки субагентов в том же файле пропускаются.
pub fn parse(text: &str) -> Vec<Response> {
    let skip_side = text.contains("\"isSidechain\":false");
    let mut out: Vec<Response> = Vec::new();
    let mut by_msg: HashMap<String, usize> = HashMap::new();
    let mut by_call: HashMap<String, (usize, usize)> = HashMap::new();
    let (mut turn_start, mut compact) = (false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        if skip_side && r["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        match r["type"].as_str() {
            Some("system") if r["subtype"].as_str() == Some("compact_boundary") => compact = true,
            Some("user") => {
                if r["isMeta"].as_bool() == Some(true) || r["isCompactSummary"].as_bool() == Some(true) {
                    continue;
                }
                match &r["message"]["content"] {
                    Value::String(_) => turn_start = true,
                    Value::Array(blocks) => {
                        for b in blocks {
                            match b["type"].as_str() {
                                Some("tool_result") => {
                                    if let Some(&(i, j)) = b["tool_use_id"].as_str().and_then(|id| by_call.get(id)) {
                                        out[i].calls[j].result_chars = result_chars(&b["content"]);
                                    }
                                }
                                Some("text") => turn_start = true,
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("assistant") => {
                let m = &r["message"];
                let model = m["model"].as_str().unwrap_or("");
                if model == "<synthetic>" {
                    continue;
                }
                let id = m["id"].as_str().map(str::to_string).unwrap_or_else(|| r["uuid"].as_str().unwrap_or("").to_string());
                let i = *by_msg.entry(id.clone()).or_insert_with(|| {
                    out.push(Response {
                        msg_id: id,
                        ts: r["timestamp"].as_str().unwrap_or("").to_string(),
                        model: model.to_string(),
                        turn_start: std::mem::take(&mut turn_start),
                        after_compact: std::mem::take(&mut compact),
                        ..Default::default()
                    });
                    out.len() - 1
                });
                let u = &m["usage"];
                if u.is_object() {
                    let n = |k: &str| u[k].as_u64().unwrap_or(0);
                    let r = &mut out[i];
                    (r.input, r.output, r.cache_read, r.cache_write) = (n("input_tokens"), n("output_tokens"), n("cache_read_input_tokens"), n("cache_creation_input_tokens"));
                    r.tokens = r.input + r.output + r.cache_read + r.cache_write;
                }
                for b in m["content"].as_array().into_iter().flatten() {
                    if b["type"].as_str() == Some("tool_use") {
                        let c = call_of(b);
                        if !c.id.is_empty() && by_call.contains_key(&c.id) {
                            continue;
                        }
                        by_call.insert(c.id.clone(), (i, out[i].calls.len()));
                        out[i].calls.push(c);
                    }
                }
            }
            _ => {}
        }
    }
    out
}
