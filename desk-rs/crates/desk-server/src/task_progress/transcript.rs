use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use super::parse::{parse_marker, plan_steps};
use super::{ProgressItem, INSTRUCTION_KEY};

// ---------- разбор транскрипта ----------

/// Что агент сейчас делает, по последней записи.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastTurn {
    /// Ждёт модель: последний — запрос или результат инструмента.
    Thinking,
    /// Модель вызвала инструмент, он идёт.
    Tool(String),
    /// Модель закончила ответ (`end_turn`) — ждёт человека.
    Waiting,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub percent: u8,
    pub note: Option<String>,
    pub at: Option<DateTime<Utc>>,
}

/// Состояние одного транскрипта; кормится строками по мере дописывания.
#[derive(Debug, Clone, Default)]
pub struct TranscriptState {
    pub(super) seq: u64,
    /// Снимок последнего `TodoWrite`.
    todos: Option<(u64, Vec<ProgressItem>)>,
    /// Задачи `TaskCreate`/`TaskUpdate` по id, в порядке создания.
    tasks: BTreeMap<u64, ProgressItem>,
    tasks_seq: u64,
    /// `TaskCreate`, чей id ещё не пришёл в результате.
    pending_create: HashMap<String, ProgressItem>,
    /// Пункты последнего `ExitPlanMode`.
    plan: Option<Vec<ProgressItem>>,
    pub markers: Vec<Marker>,
    pub last: Option<LastTurn>,
    /// Вызовы инструментов без результата (id, имя): пока они есть, агент работает, а не простаивает —
    /// в том числе когда из параллельных вызовов один уже вернулся, а долгий Bash ещё идёт.
    running: Vec<(String, String)>,
    pub last_at: Option<DateTime<Utc>>,
    pub first_at: Option<DateTime<Utc>>,
    pub saw_instruction: bool,
}

impl TranscriptState {
    pub fn feed(&mut self, text: &str) {
        for line in text.lines() {
            self.feed_line(line);
        }
    }

    pub fn feed_line(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() || !line.starts_with('{') {
            return;
        }
        if line.contains(INSTRUCTION_KEY) {
            self.saw_instruction = true;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "user" && kind != "assistant" {
            return;
        }
        // Субагенты старых версий писали в тот же файл — их списки не про задачу.
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        self.seq += 1;
        let at = v.get("timestamp").and_then(Value::as_str).and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
        if at.is_some() {
            self.first_at = self.first_at.or(at);
            self.last_at = at;
        }
        let message = v.get("message");
        let content = message.and_then(|m| m.get("content"));
        let blocks: &[Value] = content.and_then(Value::as_array).map_or(&[], Vec::as_slice);
        if kind == "user" {
            for b in blocks.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result")) {
                let id = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                self.running.retain(|(r, _)| r != id);
                if let Some(item) = self.pending_create.remove(id) {
                    if let Some(n) = created_task_id(&v, b) {
                        self.tasks.insert(n, item);
                        self.tasks_seq = self.seq;
                    }
                }
            }
            if v.get("isMeta").and_then(Value::as_bool) != Some(true) {
                self.last = Some(self.busy_or(LastTurn::Thinking));
            }
            return;
        }
        // assistant
        let stop = message.and_then(|m| m.get("stop_reason")).and_then(Value::as_str);
        let mut has_tool = false;
        for b in blocks {
            match b.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = b.get("text").and_then(Value::as_str).unwrap_or("");
                    if let Some((percent, note)) = parse_marker(text) {
                        self.markers.push(Marker { percent, note, at });
                    }
                }
                Some("tool_use") => {
                    let name = b.get("name").and_then(Value::as_str).unwrap_or("");
                    self.tool_use(name, b.get("id").and_then(Value::as_str).unwrap_or(""), b.get("input").unwrap_or(&Value::Null));
                    has_tool = true;
                    self.running.push((b.get("id").and_then(Value::as_str).unwrap_or("").to_string(), name.to_string()));
                    self.last = Some(LastTurn::Tool(name.to_string()));
                }
                _ => {}
            }
        }
        if stop == Some("end_turn") {
            self.running.clear();
            self.last = Some(LastTurn::Waiting);
        } else if !has_tool {
            // Мысль или текст посреди ответа — модель ещё думает (или ждёт ещё идущий инструмент).
            self.last = Some(self.busy_or(LastTurn::Thinking));
        }
    }

    /// Идущий инструмент (последний из вызванных без результата), иначе `idle`.
    fn busy_or(&self, idle: LastTurn) -> LastTurn {
        self.running.last().map_or(idle, |(_, name)| LastTurn::Tool(name.clone()))
    }

    fn tool_use(&mut self, name: &str, id: &str, input: &Value) {
        match name {
            "TodoWrite" => {
                let todos = input.get("todos").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
                let items = todos
                    .iter()
                    .map(|t| {
                        let status = norm_status(t.get("status").and_then(Value::as_str));
                        let text = active_text(t, &status, "content");
                        ProgressItem { text: text.unwrap_or_default(), status }
                    })
                    .collect();
                self.todos = Some((self.seq, items));
            }
            "TaskCreate" => {
                let text = str_field(input, "subject").or_else(|| str_field(input, "description")).unwrap_or_default();
                self.pending_create.insert(id.to_string(), ProgressItem { text, status: "pending".into() });
            }
            "TaskUpdate" => {
                let Some(n) = input.get("taskId").and_then(|t| t.as_str().map(String::from).or_else(|| t.as_u64().map(|n| n.to_string()))) else {
                    return;
                };
                let Ok(n) = n.trim_start_matches('#').parse::<u64>() else { return };
                let status = input.get("status").and_then(Value::as_str);
                if status == Some("deleted") {
                    self.tasks.remove(&n);
                } else {
                    let item = self.tasks.entry(n).or_insert_with(|| ProgressItem { text: format!("#{n}"), status: "pending".into() });
                    if let Some(s) = status {
                        item.status = norm_status(Some(s));
                    }
                    if let Some(subject) = str_field(input, "subject") {
                        item.text = subject;
                    }
                    if item.status == "in_progress" {
                        if let Some(active) = str_field(input, "activeForm") {
                            item.text = active;
                        }
                    }
                }
                self.tasks_seq = self.seq;
            }
            "ExitPlanMode" => {
                if let Some(plan) = input.get("plan").and_then(Value::as_str) {
                    let steps = plan_steps(plan);
                    if !steps.is_empty() {
                        self.plan = Some(steps);
                    }
                }
            }
            _ => {}
        }
    }

    /// Последний список задач агента: из `TaskCreate`/`TaskUpdate` или `TodoWrite`, что новее.
    pub fn todo_list(&self) -> Option<Vec<ProgressItem>> {
        let todos = self.todos.as_ref().filter(|(_, t)| !t.is_empty());
        match todos {
            Some((seq, items)) if self.tasks.is_empty() || *seq > self.tasks_seq => Some(items.clone()),
            _ if !self.tasks.is_empty() => Some(self.tasks.values().cloned().collect()),
            _ => None,
        }
    }

    /// `TodoWrite` новее файлов-задач `TaskCreate`/`TaskUpdate`.
    pub(super) fn todo_newer(&self) -> bool {
        self.todos.as_ref().is_some_and(|(seq, _)| *seq > self.tasks_seq)
    }

    pub fn plan(&self) -> Option<&Vec<ProgressItem>> {
        self.plan.as_ref()
    }
}

/// id созданной задачи: `toolUseResult.task.id` или «Task #12 created…» в тексте результата.
fn created_task_id(entry: &Value, block: &Value) -> Option<u64> {
    let from_result = entry.get("toolUseResult").and_then(|r| r.get("task")).and_then(|t| t.get("id")).and_then(json_u64);
    if from_result.is_some() {
        return from_result;
    }
    static TASK_NO: Lazy<Regex> = Lazy::new(|| Regex::new(r"Task #(\d+)").unwrap());
    let text = match block.get("content") {
        Some(Value::String(s)) => Cow::Borrowed(s.as_str()),
        Some(other) => Cow::Owned(other.to_string()),
        None => Cow::Borrowed(""),
    };
    TASK_NO.captures(&text).and_then(|c| c[1].parse().ok())
}

/// Число из JSON: настоящее или строкой.
pub(super) fn json_u64(v: &Value) -> Option<u64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64())
}

/// Текст пункта: у идущего — `activeForm`, иначе (и если его нет) — поле `key`.
pub(super) fn active_text(v: &Value, status: &str, key: &str) -> Option<String> {
    if status == "in_progress" { str_field(v, "activeForm").or_else(|| str_field(v, key)) } else { str_field(v, key) }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

pub(super) fn norm_status(s: Option<&str>) -> String {
    match s {
        Some("completed") | Some("done") => "completed",
        Some("in_progress") | Some("in-progress") => "in_progress",
        _ => "pending",
    }
    .to_string()
}
