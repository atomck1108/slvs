//! История прошлой сессии из транскрипта Claude Code: `~/.claude/projects/<папка>/<id>.jsonl`
//! (как `getSessionMessages` SDK, упрощённо: основная ветка от последнего листа к корню,
//! плюс параллельные куски того же ответа и их результаты; сайдчейны и isMeta не показываются).
//! Ленты субагентов — из `<id>/subagents/agent-*.jsonl`: элементы с `parent_id` вызова Task/Agent
//! идут сразу за ним.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::Value;

use crate::transcript::{is_subagent_tool, tool_result_text, Transcript, CLIPPED};
use crate::types::{ChatItem, ToolStatus};
use crate::util::new_id;
use crate::uploads::Uploads;

/// Папка настроек Claude Code: `CLAUDE_CONFIG_DIR` или `~/.claude`.
pub fn claude_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    dirs::home_dir().unwrap_or_default().join(".claude")
}

/// Имя папки транскриптов для `cwd`, как у Claude Code 2.1: каждая UTF-16-единица, кроме
/// латиницы и цифр, — `-` (кириллица — один `-`, эмодзи — два); длиннее 200 — обрезка и
/// `-<хэш в base36>` (`Math.abs` от 32-битного `h = h*31 + c`).
pub fn project_slug(cwd: &str) -> String {
    let units: Vec<u16> = cwd.encode_utf16().collect();
    let slug: String = units
        .iter()
        .map(|&u| if u < 128 && (u as u8).is_ascii_alphanumeric() { u as u8 as char } else { '-' })
        .collect();
    if slug.len() <= 200 {
        return slug;
    }
    let mut h: i32 = 0;
    for &u in &units {
        h = h.wrapping_shl(5).wrapping_sub(h).wrapping_add(u as i32);
    }
    format!("{}-{}", &slug[..200], base36((h as i64).unsigned_abs()))
}

fn base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut out = String::new();
    while n > 0 {
        out.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    out.chars().rev().collect()
}

fn is_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok()
}

/// Файл транскрипта: сначала по папке cwd, потом по всем проектам (длинные пути CLI сокращает).
pub fn find_transcript(config_dir: &Path, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    if !is_uuid(session_id) {
        return None;
    }
    let projects = config_dir.join("projects");
    let name = format!("{session_id}.jsonl");
    let nonempty = |p: &Path| std::fs::metadata(p).map(|m| m.is_file() && m.len() > 0).unwrap_or(false);
    if let Some(cwd) = cwd {
        let p = projects.join(project_slug(cwd)).join(&name);
        if nonempty(&p) {
            return Some(p);
        }
    }
    let entries = std::fs::read_dir(&projects).ok()?;
    entries.flatten().map(|e| e.path().join(&name)).find(|p| nonempty(p))
}

/// Запись транскрипта в том виде, в каком её держит [`HistoryCache`]: поля для цепочки и
/// содержимое сообщения одной JSON-строкой (картинки выброшены, результаты инструментов обрезаны).
/// Строка вместо дерева `Value` — в несколько раз меньше памяти; разбирается заново только для
/// сообщений основной ветки.
#[derive(Debug, Clone)]
struct Entry {
    uuid: String,
    parent: Option<String>,
    kind: String,
    sidechain: bool,
    meta: bool,
    team: bool,
    message_id: Option<String>,
    tool_result: bool,
    /// `compact_boundary`: (head, anchor, tail) сохранённого куска.
    preserved: Option<Box<(String, String, String)>>,
    timestamp: Option<String>,
    content: Box<str>,
}

impl Entry {
    fn is_message(&self) -> bool {
        self.kind == "user" || self.kind == "assistant"
    }

    fn main_line(&self) -> bool {
        !self.sidechain && !self.team && self.kind != "progress"
    }

    fn message_id(&self) -> Option<&str> {
        (self.kind == "assistant").then_some(self.message_id.as_deref()).flatten()
    }

    fn is_tool_result(&self) -> bool {
        self.tool_result
    }
}

/// Картинки в истории не показываются (только «[изображение]»), их base64 — львиная доля транскрипта.
fn strip_images(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(strip_images),
        Value::Object(o) => {
            if o.get("type").and_then(Value::as_str) == Some("image") {
                o.remove("source");
            }
            if let Some(c) = o.get_mut("content") {
                strip_images(c);
            }
        }
        _ => {}
    }
}

/// Результаты инструментов сразу в том виде, в каком их покажет лента (обрезанные до
/// `RESULT_LIMIT`): полный вывод команд — основная часть транскрипта без картинок.
fn clip_tool_results(content: &mut Value) -> bool {
    let Value::Array(blocks) = content else { return false };
    let mut any = false;
    for b in blocks.iter_mut().filter_map(Value::as_object_mut) {
        if b.get("type").and_then(Value::as_str) == Some("tool_result") {
            let text = tool_result_text(b.get("content").unwrap_or(&Value::Null));
            b.insert("content".into(), Value::String(text));
            b.insert(CLIPPED.into(), Value::Bool(true));
            any = true;
        }
    }
    any
}

fn parse_entry(line: &str) -> Option<Entry> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let Value::Object(mut v) = serde_json::from_str::<Value>(line).ok()? else { return None };
    let kind = v.get("type")?.as_str()?.to_string();
    if !matches!(kind.as_str(), "user" | "assistant" | "progress" | "system" | "attachment") {
        return None;
    }
    let text = |v: &serde_json::Map<String, Value>, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let uuid = text(&v, "uuid")?;
    let preserved = (kind == "system" && v.get("subtype").and_then(Value::as_str) == Some("compact_boundary"))
        .then(|| {
            let seg = v.get("compactMetadata")?.get("preservedSegment")?;
            let f = |k: &str| seg.get(k).and_then(Value::as_str).map(str::to_string);
            Some(Box::new((f("headUuid")?, f("anchorUuid")?, f("tailUuid")?)))
        })
        .flatten();
    let mut message_id = None;
    let mut tool_result = false;
    let mut content = Value::Null;
    if let Some(Value::Object(mut msg)) = v.remove("message") {
        message_id = msg.get("id").and_then(Value::as_str).map(str::to_string);
        if let Some(mut c) = msg.remove("content") {
            strip_images(&mut c);
            tool_result = clip_tool_results(&mut c) && kind == "user";
            content = c;
        }
    }
    Some(Entry {
        parent: text(&v, "parentUuid"),
        sidechain: v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false),
        // Сводка после сжатия контекста («This session is being continued…») — служебная, как isMeta.
        meta: ["isMeta", "isCompactSummary"].iter().any(|k| v.get(*k).and_then(Value::as_bool) == Some(true)),
        team: v.get("teamName").is_some_and(|t| !t.is_null()),
        timestamp: text(&v, "timestamp"),
        uuid,
        kind,
        message_id,
        tool_result,
        preserved,
        content: content.to_string().into_boxed_str(),
    })
}

fn parse_entries(text: &str) -> Vec<Entry> {
    text.lines().filter_map(parse_entry).collect()
}

/// Переподвешивает сохранённый при сжатии кусок (`compact_boundary.compactMetadata.preservedSegment`).
/// Сама граница сжатия у CLI — корень (`parentUuid: null`), а до сохранённого куска в цепочке
/// идёт весь разговор до сжатия: границу подвешиваем к прежнему родителю `head`, иначе история
/// обрывалась на последнем сжатии. Повторный вызов ничего не меняет: у границы уже есть родитель.
fn relink_compaction(entries: &mut [Entry]) {
    let segments: Vec<(String, (String, String, String))> =
        entries.iter().filter_map(|e| Some((e.uuid.clone(), e.preserved.as_deref()?.clone()))).collect();
    for (boundary, (head, anchor, tail)) in segments {
        let before = entries.iter().find(|e| e.uuid == head).and_then(|e| e.parent.clone()).filter(|p| *p != anchor);
        if let Some(b) = entries.iter_mut().find(|e| e.uuid == boundary && e.parent.is_none()) {
            b.parent = before;
        }
        for e in entries.iter_mut() {
            if e.uuid == head {
                e.parent = Some(anchor.clone());
            } else if e.parent.as_deref() == Some(anchor.as_str()) {
                e.parent = Some(tail.clone());
            }
        }
    }
}

/// Номера сообщений основной ветки разговора в `entries`, по порядку.
fn main_chain(entries: &[Entry]) -> Vec<usize> {
    let order: HashMap<String, usize> = entries.iter().enumerate().map(|(i, e)| (e.uuid.clone(), i)).collect();
    let by_id: HashMap<String, &Entry> = entries.iter().map(|e| (e.uuid.clone(), e)).collect();
    let main_parents: HashSet<&str> = entries.iter().filter(|e| e.main_line()).filter_map(|e| e.parent.as_deref()).collect();
    // Последний лист основной линии, от него — первое сообщение вверх по цепочке.
    let mut leaf: Option<&Entry> = None;
    for e in entries.iter().rev().filter(|e| e.main_line() && !main_parents.contains(e.uuid.as_str())) {
        let mut cur = Some(e);
        let mut seen = HashSet::new();
        while let Some(c) = cur {
            if !seen.insert(c.uuid.clone()) {
                break;
            }
            if c.is_message() {
                leaf = Some(c);
                break;
            }
            cur = c.parent.as_deref().and_then(|p| by_id.get(p).copied());
        }
        if leaf.is_some() {
            break;
        }
    }
    let Some(leaf) = leaf else { return Vec::new() };
    let mut chain = Vec::new();
    let mut in_chain = HashSet::new();
    let mut cur = Some(leaf);
    while let Some(c) = cur {
        if !in_chain.insert(c.uuid.clone()) {
            break;
        }
        chain.push(c);
        cur = c.parent.as_deref().and_then(|p| by_id.get(p).copied());
    }
    // Параллельные вызовы инструментов CLI пишет ветками: куски того же ответа (тот же message.id)
    // и результаты к ним не попадают в одну цепочку — добираем их.
    let chain_msg_ids: HashSet<&str> = chain.iter().filter_map(|e| e.message_id()).collect();
    let mut extra: Vec<&Entry> = Vec::new();
    loop {
        let before = extra.len();
        for e in entries.iter() {
            if in_chain.contains(&e.uuid) || e.sidechain || !e.is_message() {
                continue;
            }
            let Some(parent) = e.parent.as_deref() else { continue };
            if !in_chain.contains(parent) {
                continue;
            }
            let sibling = e.message_id().is_some_and(|id| chain_msg_ids.contains(id));
            if sibling || e.is_tool_result() {
                in_chain.insert(e.uuid.clone());
                extra.push(e);
            }
        }
        if extra.len() == before {
            break;
        }
    }
    let mut all: Vec<usize> = chain
        .into_iter()
        .chain(extra)
        .filter(|e| e.is_message() && !e.meta && !e.sidechain)
        .filter_map(|e| order.get(&e.uuid).copied())
        .collect();
    all.sort_unstable();
    all
}

/// Элементы чата из текста транскрипта (jsonl).
pub fn history_from_jsonl(text: &str, uploads: Option<&Uploads>) -> Vec<ChatItem> {
    let mut entries = parse_entries(text);
    relink_compaction(&mut entries);
    history_from_entries(&entries, uploads, &[])
}

/// Лента субагента и сведения о нём из `agent-<id>.meta.json`.
#[derive(Debug, Default)]
pub struct SubagentLog {
    /// Вызов Task/Agent, запустивший субагента.
    pub tool_use_id: String,
    pub background: bool,
    /// CLI отметил, что субагент закончил (у фонового — вместо уведомления, которого в истории нет).
    pub finished: bool,
    pub model: Option<String>,
    pub items: Vec<ChatItem>,
}

impl SubagentLog {
    fn last_text(&self) -> Option<&str> {
        self.items.iter().rev().find_map(|i| match i {
            ChatItem::Assistant { text, parent_id: Some(p), .. } if *p == self.tool_use_id => Some(text.as_str()),
            _ => None,
        })
    }

    fn last_ts(&self) -> Option<String> {
        self.items
            .iter()
            .map(|i| match i {
                ChatItem::Tool { ts, end_ts, .. } => end_ts.clone().unwrap_or_else(|| ts.clone()),
                ChatItem::Assistant { ts, .. } => ts.clone(),
                _ => String::new(),
            })
            .max()
            .filter(|t| !t.is_empty())
    }
}

/// Папка субагентов транскрипта `<id>.jsonl`: `<id>/subagents`.
pub fn subagents_dir(transcript: &Path) -> PathBuf {
    transcript.with_extension("").join("subagents")
}

/// Элементы ленты субагента (`agent-<id>.jsonl`) с `parent_id` = `parent`, и модель первого ответа.
/// Запись идёт одной цепочкой; первая реплика — задание от родителя, её не показываем.
pub fn subagent_items(text: &str, parent: &str, uploads: Option<&Uploads>) -> (Vec<ChatItem>, Option<String>) {
    let mut t = Transcript::new();
    let mut model = None;
    let mut last_ts: Option<String> = None;
    for line in text.lines() {
        let Ok(Value::Object(mut v)) = serde_json::from_str::<Value>(line.trim()) else { continue };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("").to_string();
        if !(kind == "user" || kind == "assistant") || v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let uuid = v.get("uuid").and_then(Value::as_str).map(str::to_string).unwrap_or_else(new_id);
        if let Some(ts) = v.get("timestamp").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            last_ts = Some(ts.to_string());
        }
        let Some(Value::Object(mut msg)) = v.remove("message") else { continue };
        let mut content = msg.remove("content").unwrap_or(Value::Null);
        strip_images(&mut content);
        clip_tool_results(&mut content);
        if kind == "assistant" {
            if model.is_none() {
                model = msg.get("model").and_then(Value::as_str).filter(|m| !m.is_empty() && !m.starts_with('<')).map(str::to_string);
            }
            t.apply_assistant(&content, &uuid, Some(parent), &mut Default::default(), last_ts.as_deref());
        } else {
            t.apply_user(&content, &uuid, false, uploads, last_ts.as_deref());
        }
    }
    (t.items, model)
}

/// Все субагенты из папки `dir` (`agent-*.meta.json` с `toolUseId` и `agent-*.jsonl` рядом).
pub fn load_subagents(dir: &Path, uploads: Option<&Uploads>) -> Vec<SubagentLog> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let stem = subagent_stem(&path)?;
            read_subagent(dir, &path, stem, uploads)
        })
        .collect()
}

/// `agent-<id>` из `agent-<id>.meta.json`.
fn subagent_stem(path: &Path) -> Option<&str> {
    path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".meta.json"))
}

/// Субагент по `agent-<id>.meta.json` и `agent-<id>.jsonl` рядом; без `toolUseId` — `None`.
fn read_subagent(dir: &Path, meta_path: &Path, stem: &str, uploads: Option<&Uploads>) -> Option<SubagentLog> {
    let meta = std::fs::read_to_string(meta_path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
    let tool_use_id = meta.get("toolUseId").and_then(Value::as_str).filter(|t| !t.is_empty())?;
    let text = std::fs::read_to_string(dir.join(format!("{stem}.jsonl"))).unwrap_or_default();
    let (items, model) = subagent_items(&text, tool_use_id, uploads);
    let picked = meta.get("pickedEffortModel").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_string);
    Some(SubagentLog {
        tool_use_id: tool_use_id.to_string(),
        background: meta.get("requestShape").and_then(Value::as_str) == Some("background"),
        finished: meta.get("finished").and_then(Value::as_bool) == Some(true),
        model: model.or(picked),
        items,
    })
}

/// Размер и время изменения файла; нет файла — `None`.
type FileStamp = Option<(u64, Option<SystemTime>)>;

fn file_stamp(path: &Path) -> FileStamp {
    std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

/// Субагент в [`HistoryCache`]: разобран, пока его `.meta.json` и `.jsonl` не менялись.
struct CachedSubagent {
    stem: String,
    stamp: (FileStamp, FileStamp),
    log: Option<SubagentLog>,
}

/// Субагенты папки `dir`: неизменные файлы — из `old` (только `stat`), новые и изменённые — читаются.
/// Второе — набор отличается от `old` (лента собирается заново).
fn refresh_subagents(dir: &Path, uploads: Option<&Uploads>, old: Vec<CachedSubagent>) -> (Vec<CachedSubagent>, bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (Vec::new(), !old.is_empty()) };
    let old_order: Vec<String> = old.iter().map(|c| c.stem.clone()).collect();
    let mut old: HashMap<String, CachedSubagent> = old.into_iter().map(|c| (c.stem.clone(), c)).collect();
    let mut changed = false;
    let mut out = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        let Some(stem) = subagent_stem(&path) else { continue };
        let stamp = (file_stamp(&path), file_stamp(&dir.join(format!("{stem}.jsonl"))));
        match old.remove(stem) {
            Some(c) if c.stamp == stamp => out.push(c),
            _ => {
                changed = true;
                let log = read_subagent(dir, &path, stem, uploads);
                out.push(CachedSubagent { stem: stem.to_string(), stamp, log });
            }
        }
    }
    changed |= !old.is_empty() || out.iter().map(|c| &c.stem).ne(old_order.iter());
    (out, changed)
}

/// Вставляет ленты субагентов сразу за их вызовом (вложенные — за вызовом внутри ленты родителя)
/// и дополняет вызовы сведениями: модель, фон, итог фонового субагента.
fn attach_subagents(items: Vec<ChatItem>, subagents: &[&SubagentLog]) -> Vec<ChatItem> {
    if subagents.is_empty() {
        return items;
    }
    let by_id: HashMap<&str, &SubagentLog> = subagents.iter().map(|s| (s.tool_use_id.as_str(), *s)).collect();
    let mut taken = HashSet::new();
    let mut out = Vec::with_capacity(items.len() + subagents.iter().map(|s| s.items.len()).sum::<usize>());
    fn push<'a>(item: ChatItem, by_id: &HashMap<&str, &'a SubagentLog>, taken: &mut HashSet<&'a str>, out: &mut Vec<ChatItem>) {
        let log = by_id.get(item.id()).copied().filter(|_| matches!(&item, ChatItem::Tool { name, .. } if is_subagent_tool(name)));
        let Some(log) = log.filter(|l| taken.insert(l.tool_use_id.as_str())) else {
            out.push(item);
            return;
        };
        let mut item = item;
        if let ChatItem::Tool { status, result, end_ts, subagent, .. } = &mut item {
            let info = subagent.get_or_insert_with(Default::default);
            info.background |= log.background;
            if info.model.is_none() {
                info.model = log.model.clone();
            }
            if *status == ToolStatus::Running && log.finished {
                *status = ToolStatus::Ok;
                *result = Some(log.last_text().unwrap_or("").to_string());
                *end_ts = log.last_ts();
            }
        }
        out.push(item);
        for child in &log.items {
            push(child.clone(), by_id, taken, out);
        }
    }
    for item in items {
        push(item, &by_id, &mut taken, &mut out);
    }
    out
}

/// Элементы чата из разобранных записей (сжатие уже переподвешено).
fn history_from_entries(entries: &[Entry], uploads: Option<&Uploads>, subagents: &[&SubagentLog]) -> Vec<ChatItem> {
    let mut transcript = Transcript::new();
    // Запись без `timestamp` (старый CLI) берёт время предыдущей, а не «сейчас».
    let mut last_ts: Option<&str> = None;
    for i in main_chain(entries) {
        let e = &entries[i];
        let content: Value = serde_json::from_str(&e.content).unwrap_or(Value::Null);
        let ts = e.timestamp.as_deref().filter(|t| !t.is_empty()).or(last_ts);
        last_ts = ts;
        if e.kind == "assistant" {
            transcript.apply_assistant(&content, &e.uuid, None, &mut Default::default(), ts);
        } else {
            transcript.apply_user(&content, &e.uuid, true, uploads, ts);
        }
    }
    // Инструменты без результата в истории — прерванные вызовы.
    attach_subagents(transcript.items, subagents)
        .into_iter()
        .map(|item| match item {
            ChatItem::Tool { id, ts, name, input, status: ToolStatus::Running, parent_id, subagent, .. } => ChatItem::Tool {
                id,
                ts,
                name,
                input,
                status: ToolStatus::Error,
                result: Some("Нет результата (сессия прервана)".into()),
                parent_id,
                end_ts: None,
                subagent,
            },
            other => other,
        })
        .collect()
}

/// Сколько транскриптов держит [`HistoryCache`]: контекст доски читает до трёх прежних частей
/// разговора и текущую (`board::context`), с запасом.
pub const HISTORY_CACHE_FILES: usize = 5;

/// Разобранный транскрипт: записи до `consumed` байт файла (до конца последней целой строки).
struct CachedTranscript {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
    consumed: u64,
    /// Последние байты перед `consumed`: файл дописан, а не переписан, если они на месте.
    tail: Vec<u8>,
    entries: Vec<Entry>,
    /// Папка вложений, с которой собраны `subagents` и `items`.
    uploads: Option<PathBuf>,
    subagents: Vec<CachedSubagent>,
    /// Готовая лента по `entries` и `subagents` (без недописанной строки).
    items: Option<Vec<ChatItem>>,
}

/// Как пришлось читать транскрипт (для логов и тестов).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryRead {
    /// Файл не менялся — записи из памяти.
    Cached,
    /// Файл дописан — разобран только хвост.
    Appended,
    /// Прочитан целиком (впервые или файл переписан).
    Full,
}

/// Кэш разобранных транскриптов по пути, размеру и времени изменения (последние
/// [`HISTORY_CACHE_FILES`] файлов). Повторное открытие истории не читает файл заново, а дописанный
/// Claude Code транскрипт разбирается с места, где остановились. В записях нет картинок и лишних полей.
/// Готовая лента и ленты субагентов тоже держатся: файл субагента читается, только если изменился.
#[derive(Default)]
pub struct HistoryCache {
    files: Mutex<VecDeque<CachedTranscript>>,
}

const TAIL_CHECK: u64 = 256;

impl HistoryCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// История из файла транскрипта `path`.
    pub fn load(&self, path: &Path, uploads: Option<&Uploads>) -> std::io::Result<(Vec<ChatItem>, HistoryRead)> {
        let meta = std::fs::metadata(path)?;
        let (len, mtime) = (meta.len(), meta.modified().ok());
        let cached = {
            let mut files = self.files.lock().unwrap();
            files.iter().position(|c| c.path == path).and_then(|i| files.remove(i))
        };
        let (mut entry, how) = match cached {
            Some(c) if c.len == len && c.mtime == mtime => (c, HistoryRead::Cached),
            Some(c) if len > c.len && same_prefix(path, &c) => (c, HistoryRead::Appended),
            _ => (
                CachedTranscript {
                    path: path.to_path_buf(),
                    len: 0,
                    mtime: None,
                    consumed: 0,
                    tail: Vec::new(),
                    entries: Vec::new(),
                    uploads: None,
                    subagents: Vec::new(),
                    items: None,
                },
                HistoryRead::Full,
            ),
        };
        // Незаконченная последняя строка (Claude Code ещё пишет) в кэш не идёт: её прочтём в следующий раз.
        let mut partial = None;
        if how != HistoryRead::Cached {
            let mut file = std::fs::File::open(path)?;
            file.seek(SeekFrom::Start(entry.consumed))?;
            let mut bytes = Vec::with_capacity((len - entry.consumed) as usize);
            file.read_to_end(&mut bytes)?;
            let whole = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            entry.entries.extend(String::from_utf8_lossy(&bytes[..whole]).lines().filter_map(parse_entry));
            partial = parse_entry(&String::from_utf8_lossy(&bytes[whole..]));
            entry.consumed += whole as u64;
            let from = whole.saturating_sub(TAIL_CHECK as usize);
            if whole > 0 {
                entry.tail = if whole - from < TAIL_CHECK as usize && !entry.tail.is_empty() {
                    let mut t = std::mem::take(&mut entry.tail);
                    t.extend_from_slice(&bytes[from..whole]);
                    t[t.len().saturating_sub(TAIL_CHECK as usize)..].to_vec()
                } else {
                    bytes[from..whole].to_vec()
                };
            }
            entry.len = entry.consumed;
            entry.mtime = if entry.consumed == len { mtime } else { None };
            relink_compaction(&mut entry.entries);
            entry.items = None;
        }
        let uploads_root = uploads.map(|u| u.root().to_path_buf());
        if entry.uploads != uploads_root {
            entry.uploads = uploads_root;
            entry.subagents.clear();
            entry.items = None;
        }
        // Ленты субагентов дописываются, пока субагент работает: перечитываются только изменённые файлы.
        let (subagents, changed) = refresh_subagents(&subagents_dir(path), uploads, std::mem::take(&mut entry.subagents));
        entry.subagents = subagents;
        if changed {
            entry.items = None;
        }
        let subagents: Vec<&SubagentLog> = entry.subagents.iter().filter_map(|c| c.log.as_ref()).collect();
        let items = match partial {
            // Недописанная строка без нового сжатия: на время сборки — в конец записей. Переподвешивание
            // уже переподвешенных записей их не меняет, правится только она сама.
            Some(p) if p.preserved.is_none() => {
                entry.entries.push(p);
                relink_compaction(&mut entry.entries);
                let items = history_from_entries(&entry.entries, uploads, &subagents);
                entry.entries.pop();
                items
            }
            Some(p) => {
                let mut all = entry.entries.clone();
                all.push(p);
                relink_compaction(&mut all);
                history_from_entries(&all, uploads, &subagents)
            }
            None => entry.items.get_or_insert_with(|| history_from_entries(&entry.entries, uploads, &subagents)).clone(),
        };
        let mut files = self.files.lock().unwrap();
        files.push_front(entry);
        files.truncate(HISTORY_CACHE_FILES);
        Ok((items, how))
    }

    /// Забыть всё (память).
    pub fn clear(&self) {
        self.files.lock().unwrap().clear();
    }
}

/// Байты перед `consumed` те же, что при прошлом чтении.
fn same_prefix(path: &Path, c: &CachedTranscript) -> bool {
    let n = c.tail.len() as u64;
    if n == 0 || c.consumed < n {
        return c.consumed == 0;
    }
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut buf = vec![0u8; n as usize];
    file.seek(SeekFrom::Start(c.consumed - n)).is_ok() && file.read_exact(&mut buf).is_ok() && buf == c.tail
}

/// История сессии `session_id`, запущенной в `cwd`, через кэш разобранных транскриптов. Нет
/// транскрипта — пусто.
pub fn load_history_cached(
    cache: &HistoryCache,
    config_dir: &Path,
    session_id: &str,
    cwd: Option<&str>,
    uploads: Option<&Uploads>,
) -> Vec<ChatItem> {
    let Some(path) = find_transcript(config_dir, session_id, cwd) else { return Vec::new() };
    let started = std::time::Instant::now();
    match cache.load(&path, uploads) {
        Ok((items, how)) => {
            tracing::debug!(target: "desk_claude::history", "история {session_id}: {how:?}, {} элементов, {:?}", items.len(), started.elapsed());
            items
        }
        Err(e) => {
            tracing::warn!("не прочитать {}: {e}", path.display());
            Vec::new()
        }
    }
}

/// Последнее сообщение владельца в основной ветке транскрипта: байт, с которого начинается его
/// строка, и пузырь ленты (как в истории). Отметка CLI о прерывании хода — не сообщение владельца.
fn last_owner_message(text: &str, uploads: Option<&Uploads>) -> Option<(usize, ChatItem)> {
    let mut starts = Vec::new();
    let mut entries = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if let Some(e) = parse_entry(line) {
            starts.push(pos);
            entries.push(e);
        }
        pos += line.len();
    }
    relink_compaction(&mut entries);
    let mut transcript = Transcript::new();
    let mut last = None;
    for i in main_chain(&entries) {
        let e = &entries[i];
        if e.kind != "user" || e.tool_result {
            continue;
        }
        let content: Value = serde_json::from_str(&e.content).unwrap_or(Value::Null);
        let user = transcript.apply_user(&content, &e.uuid, true, uploads, None).into_iter().find(|i| {
            matches!(i, ChatItem::User { text, .. } if !text.starts_with("[Request interrupted by user"))
        });
        if let Some(item) = user {
            last = Some((starts[i], item));
        }
    }
    last
}

fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Убрать из транскрипта `path` последнее сообщение владельца вместе со всем, что после него (ответ
/// модели): файл обрезается по началу его строки, и `--resume` его больше не увидит. `expect` —
/// текст этого сообщения в ленте панели: другой — ничего не трогать (сообщение ещё не записано или
/// последним в транскрипте оказалось иное). Возвращает убранный пузырь.
pub fn rewind_last_owner_message(path: &Path, uploads: Option<&Uploads>, expect: Option<&str>) -> anyhow::Result<ChatItem> {
    let text = std::fs::read_to_string(path)?;
    let Some((cut, item)) = last_owner_message(&text, uploads) else {
        anyhow::bail!("в транскрипте нет сообщений владельца");
    };
    if let (Some(want), ChatItem::User { text: have, .. }) = (expect, &item) {
        if !same_text(want, have) {
            anyhow::bail!("последнее сообщение в транскрипте другое: «{}»", crate::util::clip(have, 80));
        }
    }
    std::fs::OpenOptions::new().write(true).open(path)?.set_len(cut as u64)?;
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn project_slug_like_claude_code() {
        assert_eq!(project_slug("/home/user/Gearsmiths"), "-home-user-Gearsmiths");
        assert_eq!(project_slug("/tmp/claude-0/-home-user"), "-tmp-claude-0--home-user");
        // Пробел, кириллица (одна UTF-16-единица — один «-»), точка.
        assert_eq!(project_slug("/home/u/Рабочий стол/a.b"), "-home-u--------------a-b");
        // Эмодзи — две единицы UTF-16, два «-».
        assert_eq!(project_slug("/x/😀"), "-x---");
        // Длинный путь: 200 символов и хэш, как `Math.abs(h).toString(36)` в Claude Code.
        let long = format!("/home/u/{}", "a".repeat(250));
        let enc = project_slug(&long);
        assert_eq!(&enc[..200], &format!("-home-u-{}", "a".repeat(192)));
        let mut h: i32 = 0;
        for u in long.encode_utf16() {
            h = h.wrapping_mul(31).wrapping_add(u as i32);
        }
        assert_eq!(&enc[200..], format!("-{}", base36((h as i64).unsigned_abs())));
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
    }

    const BASH: &str = include_str!("../tests/fixtures/transcript_bash.jsonl");
    const PARALLEL: &str = include_str!("../tests/fixtures/transcript_parallel.jsonl");

    fn json(items: &[ChatItem]) -> String {
        serde_json::to_string(items).unwrap()
    }

    fn append(path: &Path, text: &str) {
        std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }

    /// Разбивает транскрипт по строкам на две части (по целым строкам).
    fn halves(text: &str) -> (String, String) {
        let lines: Vec<&str> = text.lines().collect();
        let mid = lines.len() / 2;
        (lines[..mid].iter().map(|l| format!("{l}\n")).collect(), lines[mid..].iter().map(|l| format!("{l}\n")).collect())
    }

    #[test]
    fn cache_reuses_unchanged_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        std::fs::write(&path, BASH).unwrap();
        let cache = HistoryCache::new();
        let (first, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Full);
        assert_eq!(json(&first), json(&history_from_jsonl(BASH, None)));
        let (again, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Cached);
        assert_eq!(json(&again), json(&first));
    }

    #[test]
    fn cache_parses_only_appended_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let (head, tail) = halves(PARALLEL);
        std::fs::write(&path, &head).unwrap();
        let cache = HistoryCache::new();
        let (part, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Full);
        assert_eq!(json(&part), json(&history_from_jsonl(&head, None)));
        append(&path, &tail);
        let (all, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Appended);
        // Тот же результат, что разбор файла целиком.
        assert_eq!(json(&all), json(&history_from_jsonl(PARALLEL, None)));
    }

    #[test]
    fn cache_rereads_rewritten_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        std::fs::write(&path, PARALLEL).unwrap();
        let cache = HistoryCache::new();
        cache.load(&path, None).unwrap();
        // Короче — переписан.
        std::fs::write(&path, BASH).unwrap();
        let (items, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Full);
        assert_eq!(json(&items), json(&history_from_jsonl(BASH, None)));
        // Длиннее, но начало другое — тоже переписан, а не дописан.
        let longer = format!("{PARALLEL}{BASH}");
        assert!(longer.len() > BASH.len());
        std::fs::write(&path, &longer).unwrap();
        let (items, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Full);
        assert_eq!(json(&items), json(&history_from_jsonl(&longer, None)));
    }

    #[test]
    fn unfinished_last_line_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let (head, tail) = halves(BASH);
        let cut = tail.len() / 2;
        // Claude Code дописывает строку: на диске пока её половина.
        std::fs::write(&path, format!("{head}{}", &tail[..cut])).unwrap();
        let cache = HistoryCache::new();
        cache.load(&path, None).unwrap();
        append(&path, &tail[cut..]);
        let (items, how) = cache.load(&path, None).unwrap();
        assert_eq!(how, HistoryRead::Appended);
        assert_eq!(json(&items), json(&history_from_jsonl(BASH, None)));
        // Последняя строка без перевода строки, но целая — тоже видна.
        let text = BASH.trim_end();
        std::fs::write(&path, text).unwrap();
        let (items, _) = cache.load(&path, None).unwrap();
        assert_eq!(json(&items), json(&history_from_jsonl(BASH, None)));
    }

    #[test]
    fn images_and_extra_fields_are_not_kept() {
        let line = r#"{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-01-01T00:00:00.000Z","toolUseResult":{"stdout":"big"},"message":{"role":"user","content":[{"type":"text","text":"смотри"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}},{"type":"tool_result","tool_use_id":"t","content":[{"type":"image","source":{"data":"BBBB"}}]}]}}"#;
        let e = parse_entry(line).unwrap();
        let text = format!("{e:?}");
        assert!(!text.contains("AAAA") && !text.contains("BBBB") && !text.contains("toolUseResult"), "{text}");
        let items = history_from_jsonl(line, None);
        assert!(matches!(&items[0], ChatItem::User { text, .. } if text == "смотри"));
    }

    #[test]
    fn long_tool_results_are_clipped_once() {
        let long = "x".repeat(crate::util::RESULT_LIMIT + 500);
        let use_line = serde_json::json!({"type":"assistant","uuid":"a1","parentUuid":null,"message":{"id":"m","content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}},
            {"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}});
        let res_line = serde_json::json!({"type":"user","uuid":"u1","parentUuid":"a1","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":long},
            {"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":long},{"type":"image","source":{"data":"AAAA"}}]}]}});
        let items = history_from_jsonl(&format!("{use_line}\n{res_line}\n"), None);
        let results: Vec<String> = items
            .iter()
            .filter_map(|i| match i {
                ChatItem::Tool { result, .. } => result.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(results[0], crate::util::clip(&long, crate::util::RESULT_LIMIT));
        assert_eq!(results[1], crate::util::clip(&format!("{long}\n[изображение]"), crate::util::RESULT_LIMIT));
    }

    /// Время элементов — из `timestamp` записей jsonl, а не время загрузки истории.
    #[test]
    fn items_carry_jsonl_timestamps() {
        let ts_of = |i: &ChatItem| match i {
            ChatItem::User { ts, .. } | ChatItem::Assistant { ts, .. } | ChatItem::Tool { ts, .. } => ts.clone(),
            _ => String::new(),
        };
        let items = history_from_jsonl(BASH, None);
        let ts: Vec<String> = items.iter().map(ts_of).collect();
        assert_eq!(ts, ["2026-11-10T07:17:31.491Z", "2026-11-10T07:17:35.532Z", "2026-11-10T07:17:38.453Z"]);
        // Конец вызова — время записи с его tool_result.
        assert!(matches!(&items[1], ChatItem::Tool { end_ts: Some(t), .. } if t == "2026-11-10T07:17:35.631Z"));
        assert!(serde_json::to_string(&items[1]).unwrap().contains(r#""endTs":"2026-11-10T07:17:35.631Z""#));

        // Запись без timestamp наследует время предыдущей.
        let a = serde_json::json!({"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-03-01T10:00:00.000Z","message":{"content":"привет"}});
        let b = serde_json::json!({"type":"assistant","uuid":"a1","parentUuid":"u1","message":{"id":"m","content":[{"type":"text","text":"ответ"}]}});
        let items = history_from_jsonl(&format!("{a}\n{b}\n"), None);
        assert_eq!(items.iter().map(ts_of).collect::<Vec<_>>(), ["2026-03-01T10:00:00.000Z", "2026-03-01T10:00:00.000Z"]);
    }

    /// Удаление последнего сообщения: обрезка транскрипта по его строке, ответ уходит вместе с ним;
    /// чужой текст в `expect` — файл не трогается.
    #[test]
    fn rewind_cuts_last_owner_message_and_its_answer() {
        let line = |v: serde_json::Value| format!("{v}\n");
        let u1 = line(serde_json::json!({"type":"user","uuid":"u1","parentUuid":null,"message":{"content":"первое"}}));
        let a1 = line(serde_json::json!({"type":"assistant","uuid":"a1","parentUuid":"u1","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}));
        let r1 = line(serde_json::json!({"type":"user","uuid":"r1","parentUuid":"a1","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}));
        let a2 = line(serde_json::json!({"type":"assistant","uuid":"a2","parentUuid":"r1","message":{"id":"m2","content":[{"type":"text","text":"готово"}]}}));
        let u2 = line(serde_json::json!({"type":"user","uuid":"u2","parentUuid":"a2","message":{"content":[{"type":"text","text":"лишнее  сообщение"}]}}));
        let stop = line(serde_json::json!({"type":"user","uuid":"i1","parentUuid":"u2","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}));
        let a3 = line(serde_json::json!({"type":"assistant","uuid":"a3","parentUuid":"i1","message":{"id":"m3","content":[{"type":"text","text":"ответ на лишнее"}]}}));
        let snap = "{\"type\":\"file-history-snapshot\",\"messageId\":\"x\"}\n";
        let keep = format!("{u1}{a1}{r1}{a2}");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        std::fs::write(&path, format!("{keep}{u2}{stop}{snap}{a3}")).unwrap();

        assert!(rewind_last_owner_message(&path, None, Some("другое")).is_err());
        assert!(std::fs::read_to_string(&path).unwrap().contains("ответ на лишнее"), "чужой текст — файл на месте");

        let item = rewind_last_owner_message(&path, None, Some("лишнее сообщение")).unwrap();
        assert!(matches!(&item, ChatItem::User { text, .. } if text == "лишнее  сообщение"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), keep);
        let texts: Vec<String> = history_from_jsonl(&keep, None)
            .iter()
            .filter_map(|i| match i {
                ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["первое", "готово"]);
        // Дальше — первое сообщение; результат инструмента сообщением владельца не считается.
        rewind_last_owner_message(&path, None, None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(rewind_last_owner_message(&path, None, None).is_err());
    }

    #[test]
    fn cache_keeps_last_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let cache = HistoryCache::new();
        for i in 0..HISTORY_CACHE_FILES + 2 {
            let p = dir.path().join(format!("{i}.jsonl"));
            std::fs::write(&p, BASH).unwrap();
            cache.load(&p, None).unwrap();
        }
        assert_eq!(cache.files.lock().unwrap().len(), HISTORY_CACHE_FILES);
        assert_eq!(cache.load(&dir.path().join("0.jsonl"), None).unwrap().1, HistoryRead::Full);
        let last = dir.path().join(format!("{}.jsonl", HISTORY_CACHE_FILES + 1));
        assert_eq!(cache.load(&last, None).unwrap().1, HistoryRead::Cached);
    }
}
