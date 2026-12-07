//! Разбор сообщений Claude в элементы чата (класс `Transcript` из claude.ts).

use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::types::{AskOption, AskQuestion, ChatAttachment, ChatItem, NoticeLevel, SubagentInfo, ToolStatus};
use crate::uploads::{attach_line_re, Uploads};
use crate::util::{clip, new_id, now_iso, RESULT_LIMIT};

fn blocks_of(content: &Value) -> impl Iterator<Item = &Map<String, Value>> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter(|b| b.get("type").is_some_and(Value::is_string))
}

fn str_field(b: &Map<String, Value>, key: &str) -> String {
    match b.get(key) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

fn btype(b: &Map<String, Value>) -> &str {
    b.get("type").and_then(Value::as_str).unwrap_or("")
}

/// Метка блока `tool_result`, чей `content` уже приведён к тексту ленты (история из кэша).
pub const CLIPPED: &str = "deskClipped";

pub fn tool_result_text(content: &Value) -> String {
    if let Value::String(s) = content {
        return clip(s, RESULT_LIMIT);
    }
    let text = blocks_of(content)
        .map(|b| match btype(b) {
            "text" => str_field(b, "text"),
            "image" => "[изображение]".to_string(),
            other => format!("[{other}]"),
        })
        .collect::<Vec<_>>()
        .join("\n");
    clip(&text, RESULT_LIMIT)
}

fn context_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^<desk-context>[\s\S]*?</desk-context>\s*").unwrap())
}

fn service_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*<(system-reminder|command-|local-command)").unwrap())
}

/// Список элементов чата с индексом по id; `upsert` заменяет элемент с тем же id.
#[derive(Debug, Default, Clone)]
pub struct Transcript {
    pub items: Vec<ChatItem>,
    pos: HashMap<String, usize>,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn find(&self, id: &str) -> Option<&ChatItem> {
        self.pos.get(id).map(|&i| &self.items[i])
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut ChatItem> {
        self.pos.get(id).copied().map(move |i| &mut self.items[i])
    }

    /// Вставляет или заменяет; возвращает копию для события `item`.
    pub fn upsert(&mut self, item: ChatItem) -> ChatItem {
        let id = item.id().to_string();
        match self.pos.get(&id) {
            Some(&i) => self.items[i] = item.clone(),
            None => {
                self.pos.insert(id, self.items.len());
                self.items.push(item.clone());
            }
        }
        item
    }

    /// Убирает элемент (сообщение, снятое из очереди); `false` — такого нет.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(i) = self.pos.remove(id) else { return false };
        self.items.remove(i);
        for p in self.pos.values_mut() {
            if *p > i {
                *p -= 1;
            }
        }
        true
    }

    pub fn notice(&mut self, level: NoticeLevel, text: impl Into<String>) -> ChatItem {
        self.upsert(ChatItem::Notice { id: new_id(), ts: now_iso(), level, text: text.into() })
    }

    /// Блоки ответа ассистента. `streamed` — id уже показанных по стриму текстовых блоков, по порядку.
    pub fn apply_assistant(
        &mut self,
        content: &Value,
        uuid: &str,
        parent_id: Option<&str>,
        streamed: &mut VecDeque<String>,
        ts: Option<&str>,
    ) -> Vec<ChatItem> {
        let ts = || ts.map(str::to_string).unwrap_or_else(now_iso);
        let mut out = Vec::new();
        for (k, block) in blocks_of(content).enumerate() {
            match btype(block) {
                "text" => {
                    // Текст субагента — в его карточку (по стриму не приходит: стрим субагентов не разбираем).
                    if let Some(parent) = parent_id {
                        let text = str_field(block, "text");
                        if text.trim().is_empty() {
                            continue;
                        }
                        let id = format!("a:{uuid}:{k}");
                        let ts = match self.find(&id) {
                            Some(prev) => item_ts(prev),
                            None => ts(),
                        };
                        out.push(self.upsert(ChatItem::Assistant { id, ts, text, streaming: false, parent_id: Some(parent.to_string()) }));
                        continue;
                    }
                    let id = streamed.pop_front().unwrap_or_else(|| format!("a:{uuid}:{k}"));
                    // Ответ, показанный по стриму, держит время начала, а не конца печати.
                    let started = match self.find(&id) {
                        Some(ChatItem::Assistant { ts, .. }) => Some(ts.clone()),
                        _ => None,
                    };
                    out.push(self.upsert(ChatItem::Assistant {
                        id,
                        ts: started.unwrap_or_else(ts),
                        text: str_field(block, "text"),
                        streaming: false,
                        parent_id: None,
                    }));
                }
                "thinking" => {
                    let text = str_field(block, "thinking").trim().to_string();
                    if !text.is_empty() && parent_id.is_none() {
                        out.push(self.upsert(ChatItem::Thinking { id: format!("th:{uuid}:{k}"), ts: ts(), text }));
                    }
                }
                "tool_use" => {
                    let id = str_field(block, "id");
                    let (prev_ts, status, result, end_ts, subagent) = match self.find(&id) {
                        Some(ChatItem::Tool { ts, status, result, end_ts, subagent, .. }) => {
                            (Some(ts.clone()), *status, result.clone(), end_ts.clone(), subagent.clone())
                        }
                        Some(other) => (Some(item_ts(other)), ToolStatus::Running, None, None, None),
                        None => (None, ToolStatus::Running, None, None, None),
                    };
                    out.push(self.upsert(ChatItem::Tool {
                        id,
                        ts: prev_ts.unwrap_or_else(ts),
                        name: str_field(block, "name"),
                        input: block.get("input").cloned().unwrap_or(Value::Null),
                        status,
                        result,
                        parent_id: parent_id.map(str::to_string),
                        end_ts,
                        subagent,
                    }));
                }
                _ => {}
            }
        }
        out
    }

    /// Результаты инструментов; в истории ещё и реплики пользователя.
    pub fn apply_user(
        &mut self,
        content: &Value,
        uuid: &str,
        with_user_text: bool,
        uploads: Option<&Uploads>,
        ts: Option<&str>,
    ) -> Vec<ChatItem> {
        let at = ts;
        let mut out = Vec::new();
        if let Value::String(s) = content {
            if with_user_text {
                out.extend(self.add_user_from_history(s, uuid, uploads, ts));
            }
            return out;
        }
        let mut texts = Vec::new();
        for block in blocks_of(content) {
            match btype(block) {
                "tool_result" => {
                    let tool_use_id = str_field(block, "tool_use_id");
                    let Some(ChatItem::Tool { id, ts, name, input, status, parent_id, mut subagent, .. }) = self.find(&tool_use_id).cloned() else {
                        continue;
                    };
                    let is_error = block.get("is_error").is_some_and(|v| v.as_bool().unwrap_or(false));
                    let status = if status == ToolStatus::Denied {
                        ToolStatus::Denied
                    } else if is_error {
                        ToolStatus::Error
                    } else {
                        ToolStatus::Ok
                    };
                    let result = match block.get("content") {
                        Some(Value::String(text)) if block.contains_key(CLIPPED) => text.clone(),
                        content => tool_result_text(content.unwrap_or(&Value::Null)),
                    };
                    // Фоновый субагент: результат вызова — только «запущен», конец придёт уведомлением.
                    if is_subagent_tool(&name) && status == ToolStatus::Ok {
                        if let Some(agent_id) = async_launch_agent(&result) {
                            let info = subagent.get_or_insert_with(Default::default);
                            info.background = true;
                            info.agent_id = (!agent_id.is_empty()).then_some(agent_id).or(info.agent_id.take());
                            let item = ChatItem::Tool { id, ts, name, input, status: ToolStatus::Running, result: None, parent_id, end_ts: None, subagent };
                            out.push(self.upsert(item));
                            continue;
                        }
                    }
                    let end_ts = Some(at.map(str::to_string).unwrap_or_else(now_iso));
                    out.push(self.upsert(ChatItem::Tool { id, ts, name, input, status, result: Some(result), parent_id, end_ts, subagent }));
                }
                "text" => texts.push(str_field(block, "text")),
                _ => {}
            }
        }
        if with_user_text && !texts.is_empty() {
            out.extend(self.add_user_from_history(&texts.join("\n"), uuid, uploads, ts));
        }
        out
    }

    /// Поправить сведения о субагенте у вызова `id`; `Some` — элемент изменился (для события `item`).
    pub fn update_subagent(&mut self, id: &str, f: impl FnOnce(&mut SubagentInfo)) -> Option<ChatItem> {
        let Some(ChatItem::Tool { name, subagent, .. }) = self.find_mut(id) else { return None };
        if !is_subagent_tool(name) {
            return None;
        }
        let before = subagent.clone();
        f(subagent.get_or_insert_with(Default::default));
        if *subagent == before {
            return None;
        }
        self.find(id).cloned()
    }

    /// Модель субагента — по его первому ответу.
    pub fn subagent_model(&mut self, parent: &str, model: &str) -> Option<ChatItem> {
        if model.is_empty() || model.starts_with('<') {
            return None;
        }
        self.update_subagent(parent, |s| {
            if s.model.is_none() {
                s.model = Some(model.to_string());
            }
        })
    }

    /// Субагент закончил (`task_notification` у фонового). Вызов, у которого уже есть итог, не трогаем.
    pub fn finish_subagent(&mut self, tool_use_id: &str, ok: bool, result: Option<String>, at: Option<&str>) -> Option<ChatItem> {
        let item = self.find_mut(tool_use_id)?;
        let ChatItem::Tool { status, result: r, end_ts, .. } = item else { return None };
        if *status != ToolStatus::Running {
            return None;
        }
        *status = if ok { ToolStatus::Ok } else { ToolStatus::Error };
        *r = Some(clip(result.as_deref().unwrap_or(""), RESULT_LIMIT));
        *end_ts = Some(at.map(str::to_string).unwrap_or_else(now_iso));
        Some(item.clone())
    }

    /// Описание субагента, который просит разрешение: вызов `tool_use_id` лежит в ленте субагента
    /// (его `parent_id` — вызов Task/Agent) или `agent_id` знаком по фоновому запуску.
    pub fn subagent_label(&self, tool_use_id: Option<&str>, agent_id: Option<&str>) -> Option<String> {
        let by_parent = tool_use_id.and_then(|id| match self.find(id) {
            Some(ChatItem::Tool { parent_id: Some(p), .. }) => self.find(p),
            _ => None,
        });
        let by_agent = || {
            let agent_id = agent_id?;
            self.items.iter().rev().find(|i| matches!(i, ChatItem::Tool { subagent: Some(s), .. } if s.agent_id.as_deref() == Some(agent_id)))
        };
        let Some(ChatItem::Tool { name, input, .. }) = by_parent.or_else(by_agent) else { return None };
        if !is_subagent_tool(name) {
            return None;
        }
        let desc = input.get("description").and_then(Value::as_str).unwrap_or("").trim();
        Some(if desc.is_empty() { input.get("subagent_type").and_then(Value::as_str).unwrap_or("субагент").to_string() } else { desc.to_string() })
    }

    fn add_user_from_history(&mut self, raw: &str, uuid: &str, uploads: Option<&Uploads>, ts: Option<&str>) -> Option<ChatItem> {
        // Служебные вставки CLI (напоминания, вывод локальных команд) не показываем.
        if service_re().is_match(raw) || raw.starts_with("Caveat:") {
            return None;
        }
        // Блоки панели для куратора и агентов доски (план, передача дел) — не текст владельца.
        let stripped = crate::injected::strip(raw);
        let raw = stripped.as_ref();
        let with_context = context_re().is_match(raw);
        let attachments: Vec<ChatAttachment> = attach_line_re()
            .captures_iter(raw)
            .filter_map(|c| uploads.and_then(|u| u.attachment_from_path(&c[1], &c[2])))
            .collect();
        let without_context = context_re().replace(raw, "");
        let text = attach_line_re().replace_all(&without_context, "").trim().to_string();
        if text.is_empty() && attachments.is_empty() {
            return None;
        }
        Some(self.upsert(ChatItem::User {
            id: format!("u:{uuid}"),
            ts: ts.map(str::to_string).unwrap_or_else(now_iso),
            text,
            with_context,
            attachments: (!attachments.is_empty()).then_some(attachments),
            queued: None,
        }))
    }
}

/// Вызов субагента: Task (старое имя) или Agent.
pub fn is_subagent_tool(name: &str) -> bool {
    name == "Task" || name == "Agent"
}

/// Результат фонового запуска субагента («Async agent launched … agentId: a7ba…»): id агента.
pub fn async_launch_agent(result: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    if !result.starts_with("Async agent launched") {
        return None;
    }
    let re = RE.get_or_init(|| Regex::new(r"agentId:\s*([A-Za-z0-9_-]+)").unwrap());
    Some(re.captures(result).map(|c| c[1].to_string()).unwrap_or_default())
}

fn item_ts(item: &ChatItem) -> String {
    match item {
        ChatItem::User { ts, .. }
        | ChatItem::Assistant { ts, .. }
        | ChatItem::Thinking { ts, .. }
        | ChatItem::Tool { ts, .. }
        | ChatItem::Permission { ts, .. }
        | ChatItem::Result { ts, .. }
        | ChatItem::Notice { ts, .. } => ts.clone(),
    }
}

/// Вопросы AskUserQuestion из входа инструмента.
pub fn parse_questions(input: &Map<String, Value>) -> Option<Vec<AskQuestion>> {
    let raw = input.get("questions")?.as_array()?;
    Some(
        raw.iter()
            .map(|q| {
                let q = q.as_object().cloned().unwrap_or_default();
                AskQuestion {
                    question: str_field(&q, "question"),
                    header: str_field(&q, "header"),
                    multi_select: q.get("multiSelect").is_some_and(truthy),
                    options: q
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|opts| {
                            opts.iter()
                                .map(|o| {
                                    let o = o.as_object().cloned().unwrap_or_default();
                                    AskOption { label: str_field(&o, "label"), description: str_field(&o, "description") }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            })
            .collect(),
    )
}

/// `Boolean(x)` из JS.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
