//! Траты агентов на задачу вне доски: чаты «Сделать с Claude» / «Взять в работу» (сессии с `task_key`
//! задачи — номер Redmine, `issue:12`, `bug:3`, `agtx:<id>` …), их субагенты и задачи своей
//! доски, заведённые из той же задачи Redmine.
//!
//! Ходы чатов в журнал метрик доски не попадают (`board::metrics::on_turn` пишет только сессии задач
//! доски и куратора), поэтому деньги чатов считаются по транскриптам Claude Code
//! (`~/.claude/projects/<папка>/<sdk id>.jsonl` и `<sdk id>/subagents/*.jsonl`): токены каждого ответа
//! модели × «Цены моделей» (`board/prices.rs`) — это **оценка**. Задачи доски — из журнала метрик
//! (настоящая стоимость BotHub там «точно»).
//!
//! `GET /api/task-cost?key=12348[&project=acme]` — сводка и разбивка (этап/чат, модель, ходы, $);
//! `GET /api/task-cost/batch?keys=12348,12349` — только итоги, для карточек доски.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::board::metrics::{PhaseModel, Tok, Turn};
use crate::board::prices::CostSettings;
use crate::Desk;

/// Этап строки разбивки: чат с задачей и его субагенты.
pub const PHASE_CHAT: &str = "chat";
pub const PHASE_SUBAGENT: &str = "subagent";

/// Ответ модели из транскрипта: модель и токены; `sub` — ветка субагента.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Usage {
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub sub: bool,
}

/// Ответы модели из транскрипта (jsonl): один на id сообщения (CLI пишет ответ кусками с одним usage).
/// `sub` — файл субагента; в общем файле ветки субагентов — по `isSidechain`.
pub fn parse_usage(text: &str, sub: bool) -> Vec<Usage> {
    let mut out: Vec<Usage> = Vec::new();
    let mut by_msg: HashMap<String, usize> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        // Быстрый отсев: разбирать стоит только ответы модели.
        if line.is_empty() || !line.contains("\"assistant\"") || !line.contains("\"usage\"") {
            continue;
        }
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        if r["type"].as_str() != Some("assistant") {
            continue;
        }
        let m = &r["message"];
        let model = m["model"].as_str().unwrap_or("");
        let u = &m["usage"];
        if model == "<synthetic>" || !u.is_object() {
            continue;
        }
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let x = Usage {
            model: model.to_string(),
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            sub: sub || r["isSidechain"].as_bool() == Some(true),
        };
        match m["id"].as_str().filter(|s| !s.is_empty()) {
            Some(id) => match by_msg.get(id) {
                Some(&i) => out[i] = x,
                None => {
                    by_msg.insert(id.to_string(), out.len());
                    out.push(x);
                }
            },
            None => out.push(x),
        }
    }
    out
}

/// Чат задачи: подпись (заголовок сессии) и ответы модели.
#[derive(Debug, Clone, Default)]
pub struct Chat {
    pub label: String,
    pub usage: Vec<Usage>,
}

/// Строка разбивки: этап (`chat`, `subagent` или этап задачи доски), подпись, модель, ходы и деньги.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub phase: String,
    pub label: String,
    pub model: String,
    pub tok: Tok,
}

/// Строки по чатам: (этап, подпись, модель) → ходы и оценка по ценам.
pub fn chat_rows(chats: &[Chat], prices: &CostSettings) -> Vec<Row> {
    let mut rows: BTreeMap<(String, String, String), Tok> = BTreeMap::new();
    for c in chats {
        for u in &c.usage {
            let model = if u.model.is_empty() { "?".to_string() } else { u.model.clone() };
            let mut t = Turn { model: model.clone(), input: u.input, output: u.output, cache_read: u.cache_read, cache_write: u.cache_write, ..Turn::default() };
            t.cost = prices.resolve(&u.model).map(|(p, _)| p.cost(&t));
            let phase = if u.sub { PHASE_SUBAGENT } else { PHASE_CHAT };
            rows.entry((phase.into(), c.label.clone(), model)).or_default().add(&t);
        }
    }
    rows.into_iter().map(|((phase, label, model), tok)| Row { phase, label, model, tok }).collect()
}

/// Строки задачи доски из свёртки метрик (`TaskStats::spend`).
pub fn board_rows(spend: &[PhaseModel], label: &str) -> Vec<Row> {
    spend.iter().map(|p| Row { phase: p.phase.clone(), label: label.to_string(), model: p.model.clone(), tok: p.tok.clone() }).collect()
}

/// Итог и разбивка: по убыванию стоимости, затем по ходам.
pub fn summary(mut rows: Vec<Row>, usd_rub: Option<f64>, sessions: usize) -> Value {
    rows.sort_by(|a, b| b.tok.cost.total_cmp(&a.tok.cost).then(b.tok.turns.cmp(&a.tok.turns)));
    let mut total = Tok::default();
    for r in &rows {
        total.merge(&r.tok);
    }
    json!({
        "spent": total.cost,
        "exact": total.exact,
        "exactTurns": total.exact_turns,
        "unpriced": total.unpriced,
        "turns": total.turns,
        "sessions": sessions,
        "breakdown": rows.iter().map(row_json).collect::<Vec<_>>(),
        "usdRub": usd_rub,
    })
}

pub fn row_json(r: &Row) -> Value {
    json!({ "phase": r.phase, "label": r.label, "model": r.model, "turns": r.tok.turns, "cost": r.tok.cost, "exact": r.tok.exact, "unpriced": r.tok.unpriced })
}

// ---------- сессии задачи ----------

/// Сессия CLI чата: sdk id, папка, заголовок.
pub type ChatSess = (String, Option<String>, String);

/// Номер задачи в пути worktree (`…/feat-12348-кнопка`, `…/12348`): только номера от 4 цифр, чтобы
/// не ловить случайные совпадения.
pub fn cwd_mentions(cwd: &str, key: &str) -> bool {
    if key.len() < 4 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    cwd.split(['/', '\\']).any(|seg| {
        seg.match_indices(key).any(|(i, _)| {
            let before = seg[..i].chars().next_back();
            let after = seg[i + key.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit())
        })
    })
}

/// Чаты задачи `key`: сохранённые и открытые сессии с этим `task_key` (в проекте `pid`, если задан),
/// и сохранённые без задачи, чья папка — worktree с номером задачи.
pub fn chat_sessions(desk: &Desk, pid: Option<&str>, key: &str) -> Vec<ChatSess> {
    chat_sessions_many(desk, pid, &[key.to_string()]).remove(key).unwrap_or_default()
}

/// То же для нескольких задач за один проход по сессиям (для `/api/task-cost/batch`).
pub fn chat_sessions_many(desk: &Desk, pid: Option<&str>, keys: &[String]) -> HashMap<String, Vec<ChatSess>> {
    let backend = desk.claude();
    let in_project = |p: &str| pid.is_none_or(|x| x == p);
    let wanted: HashSet<&str> = keys.iter().map(String::as_str).collect();
    let mut out: HashMap<String, Vec<ChatSess>> = HashMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut push = |key: &str, sess: ChatSess| {
        if seen.insert((key.to_string(), sess.0.clone())) {
            out.entry(key.to_string()).or_default().push(sess);
        }
    };
    for s in backend.active_sessions(pid, crate::claude_api::TaskFilter::Any) {
        if let (Some(k), Some(sdk)) = (s.task_key.as_deref().filter(|k| wanted.contains(k)), s.sdk_session_id.clone()) {
            push(k, (sdk, Some(s.cwd.clone()), s.title.clone()));
        }
    }
    for s in backend.all_stored_sessions() {
        if !in_project(&s.project_id) || s.coordinator == Some(true) {
            continue;
        }
        let owners: Vec<&str> = match s.task_key.as_deref() {
            Some(k) => wanted.get(k).into_iter().copied().collect(),
            None => s.cwd.as_deref().map(|c| keys.iter().map(String::as_str).filter(|k| cwd_mentions(c, k)).collect()).unwrap_or_default(),
        };
        for k in owners {
            push(k, (s.sdk_session_id.clone(), s.cwd.clone(), s.title.clone()));
        }
    }
    out
}

/// Разобранный файл: размер, время изменения, ответы.
type Cached = (u64, std::time::SystemTime, Arc<Vec<Usage>>);

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Ответы файла (с кэшем по размеру и времени изменения: страница задачи опрашивает часто).
fn load(path: &Path, sub: bool) -> Option<Arc<Vec<Usage>>> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, mtime) = (meta.len(), meta.modified().ok()?);
    if let Some((l, m, u)) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if *l == len && *m == mtime {
            return Some(u.clone());
        }
    }
    let u = Arc::new(parse_usage(&std::fs::read_to_string(path).ok()?, sub));
    cache().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (len, mtime, u.clone()));
    Some(u)
}

/// Транскрипты чатов (и файлы их субагентов) → ответы модели. Блокирующее чтение файлов.
pub fn read_chats(config_dir: &Path, sessions: &[ChatSess]) -> Vec<Chat> {
    let mut out = Vec::new();
    for (sdk, cwd, title) in sessions {
        let Some(path) = desk_claude::history::find_transcript(config_dir, sdk, cwd.as_deref()) else { continue };
        let mut usage: Vec<Usage> = load(&path, false).map(|u| u.to_vec()).unwrap_or_default();
        let subdir = path.with_extension("").join("subagents");
        if let Ok(rd) = std::fs::read_dir(&subdir) {
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
            files.sort();
            for f in files {
                if let Some(u) = load(&f, true) {
                    usage.extend(u.iter().cloned());
                }
            }
        }
        let label = if title.trim().is_empty() { "чат".to_string() } else { crate::board::store::clip(title.trim(), 60) };
        out.push(Chat { label, usage });
    }
    out
}

/// Строки чатов задачи `key` (в отдельном потоке: читает транскрипты). Второе — сколько сессий найдено.
pub async fn chats_of(desk: &Desk, pid: Option<&str>, key: &str) -> (Vec<Row>, usize) {
    let sessions = chat_sessions(desk, pid, key);
    if sessions.is_empty() {
        return (Vec::new(), 0);
    }
    let n = sessions.len();
    let prices = desk.board.metrics.cost();
    let rows = tokio::task::spawn_blocking(move || chat_rows(&read_chats(&desk_claude::history::claude_config_dir(), &sessions), &prices)).await.unwrap_or_default();
    (rows, n)
}

/// Задачи своей доски, заведённые из задачи Redmine `issue`: (проект, id, номер).
fn board_tasks_of_issue(desk: &Desk, issue: i64) -> Vec<(String, String, u64)> {
    let mut out = Vec::new();
    for pid in desk.config().project_ids() {
        if !crate::board::native(&desk.config(), &pid) {
            continue;
        }
        for t in desk.board.get(&pid).tasks.iter().filter(|t| t.redmine == Some(issue)) {
            out.push((pid.clone(), t.id.clone(), t.number));
        }
    }
    out
}

/// `GET /api/task-cost?key=…[&project=…]`.
async fn route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    let key = q.get("key").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).ok_or_else(|| ApiError::new(400, "нужен key"))?;
    let pid = q.get("project").map(String::as_str).filter(|p| !p.is_empty());
    let (mut rows, mut sessions) = chats_of(&desk, pid, &key).await;
    let mut board = Vec::new();
    if let Ok(issue) = key.parse::<i64>() {
        for (bp, id, number) in board_tasks_of_issue(&desk, issue) {
            let stats = desk.board.metrics.task_stats(&bp, &id);
            sessions += usize::from(stats.tokens.turns > 0);
            rows.extend(board_rows(&stats.spend, &format!("доска #{number}")));
            board.push(json!({ "project": bp, "id": id, "number": number, "spent": stats.tokens.cost }));
        }
    }
    let mut v = summary(rows, desk.board.metrics.cost().rate(), sessions);
    v["key"] = json!(key);
    v["board"] = json!(board);
    Ok(Json(v).into_response())
}

/// Итог для карточки: `{total, exact}`, или `None`, если тратить было не на что.
pub fn brief(rows: &[Row]) -> Option<Value> {
    let mut t = Tok::default();
    for r in rows {
        t.merge(&r.tok);
    }
    (t.turns > 0).then(|| json!({ "total": t.cost, "exact": t.exact, "unpriced": t.unpriced }))
}

/// `GET /api/task-cost/batch?keys=1,2,3[&project=…]` — итоги многих задач разом (карточки доски):
/// один проход по сессиям и одно чтение транскриптов (с тем же кэшем по размеру и времени).
/// Задачи без трат в ответ не попадают.
async fn batch(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    let keys: Vec<String> = q.get("keys").map(|k| k.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).take(200).collect()).unwrap_or_default();
    let pid = q.get("project").map(String::as_str).filter(|p| !p.is_empty());
    let sessions = chat_sessions_many(&desk, pid, &keys);
    let prices = desk.board.metrics.cost();
    let mut rows: HashMap<String, Vec<Row>> = tokio::task::spawn_blocking(move || {
        let dir = desk_claude::history::claude_config_dir();
        sessions.into_iter().map(|(k, s)| (k, chat_rows(&read_chats(&dir, &s), &prices))).collect()
    })
    .await
    .unwrap_or_default();
    for key in &keys {
        let Ok(issue) = key.parse::<i64>() else { continue };
        for (bp, id, number) in board_tasks_of_issue(&desk, issue) {
            let stats = desk.board.metrics.task_stats(&bp, &id);
            rows.entry(key.clone()).or_default().extend(board_rows(&stats.spend, &format!("доска #{number}")));
        }
    }
    let out: serde_json::Map<String, Value> = rows.iter().filter_map(|(k, r)| brief(r).map(|v| (k.clone(), v))).collect();
    Ok(Json(json!({ "costs": out, "usdRub": desk.board.metrics.cost().rate() })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/task-cost", get(route)).route("/api/task-cost/batch", get(batch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, model: &str, input: u64, output: u64, side: bool) -> String {
        json!({ "type": "assistant", "isSidechain": side, "message": { "id": id, "model": model, "usage": { "input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 0 } } }).to_string()
    }

    #[test]
    fn parses_usage_once_per_message_with_sidechains() {
        let text = [
            json!({ "type": "user", "message": { "content": "привет" } }).to_string(),
            line("m1", "claude-opus-4-7", 10, 5, false),
            line("m1", "claude-opus-4-7", 10, 50, false),
            line("m2", "claude-haiku-4-5", 100, 10, true),
            line("m3", "<synthetic>", 1, 1, false),
            "не json".into(),
        ]
        .join("\n");
        let u = parse_usage(&text, false);
        assert_eq!(u.len(), 2);
        assert_eq!((u[0].output, u[0].sub), (50, false), "кусок ответа — последний usage");
        assert!(u[1].sub, "сайдчейн — субагент");
        assert!(parse_usage(&line("x", "m", 1, 1, false), true)[0].sub, "файл субагента");
    }

    #[test]
    fn chat_rows_price_split_and_sort() {
        let prices = CostSettings::default();
        let chats = vec![
            Chat { label: "Сделать с Claude".into(), usage: vec![Usage { model: "claude-opus-4-7".into(), input: 1_000_000, ..Usage::default() }, Usage { model: "claude-opus-4-7".into(), output: 100_000, ..Usage::default() }, Usage { model: "claude-haiku-4-5".into(), input: 10_000, sub: true, ..Usage::default() }] },
            Chat { label: "Разбор".into(), usage: vec![Usage { model: "kimi-k2".into(), input: 5, ..Usage::default() }] },
        ];
        let rows = chat_rows(&chats, &prices);
        let v = summary(rows, Some(90.0), 2);
        let b = v["breakdown"].as_array().unwrap();
        assert_eq!(b.len(), 3);
        // opus: $5/M вход + $25/M выход → 5 + 2.5.
        assert_eq!((b[0]["phase"].as_str(), b[0]["model"].as_str(), b[0]["turns"].as_u64()), (Some(PHASE_CHAT), Some("claude-opus-4-7"), Some(2)));
        assert!((b[0]["cost"].as_f64().unwrap() - 7.5).abs() < 1e-9, "{}", b[0]["cost"]);
        assert_eq!(b[1]["phase"], PHASE_SUBAGENT);
        assert_eq!(b[2]["unpriced"], 1, "модель без цены");
        assert_eq!(v["turns"], 4);
        assert_eq!(v["exact"], 0.0, "по транскриптам — оценка");
        assert_eq!((v["unpriced"].as_u64(), v["sessions"].as_u64(), v["usdRub"].as_f64()), (Some(1), Some(2), Some(90.0)));
    }

    #[test]
    fn brief_sums_rows_and_skips_empty() {
        let prices = CostSettings::default();
        let chats = vec![Chat { label: "чат".into(), usage: vec![Usage { model: "claude-opus-4-7".into(), input: 1_000_000, ..Usage::default() }, Usage { model: "kimi-k2".into(), input: 5, ..Usage::default() }] }];
        let v = brief(&chat_rows(&chats, &prices)).unwrap();
        assert!((v["total"].as_f64().unwrap() - 5.0).abs() < 1e-9, "{v}");
        assert_eq!((v["exact"].as_f64(), v["unpriced"].as_u64()), (Some(0.0), Some(1)));
        assert!(brief(&[]).is_none(), "без трат — нет записи");
    }

    #[test]
    fn worktree_path_mentions_issue() {
        assert!(cwd_mentions("/home/u/wt/feat-12348-button", "12348"));
        assert!(cwd_mentions("/home/u/wt/12348", "12348"));
        assert!(!cwd_mentions("/home/u/wt/feat-123485-x", "12348"));
        assert!(!cwd_mentions("/home/u/wt/feat-12-x", "12"), "короткие номера не угадываем");
        assert!(!cwd_mentions("/home/u/wt/agtx-1", "agtx:1"));
    }

    #[test]
    fn reads_transcript_and_subagent_files() {
        let dir = std::env::temp_dir().join(format!("slvs-cost-{}", uuid::Uuid::new_v4()));
        let sdk = uuid::Uuid::new_v4().to_string();
        let cwd = "/work/feat-12348";
        let proj = dir.join("projects").join(desk_claude::history::project_slug(cwd));
        std::fs::create_dir_all(proj.join(&sdk).join("subagents")).unwrap();
        std::fs::write(proj.join(format!("{sdk}.jsonl")), line("a", "claude-opus-4-7", 10, 10, false)).unwrap();
        std::fs::write(proj.join(&sdk).join("subagents").join("agent-1.jsonl"), line("b", "claude-haiku-4-5", 10, 10, false)).unwrap();
        let chats = read_chats(&dir, &[(sdk, Some(cwd.into()), "Сделать с Claude".into())]);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].usage.iter().map(|u| u.sub).collect::<Vec<_>>(), vec![false, true]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
