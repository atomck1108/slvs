use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::util::iso_now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalKind {
    /// Разрешение инструмента: можно ответить кнопкой в уведомлении.
    Tool,
    /// `AskUserQuestion`: ответ — только в панели.
    Question,
    /// `ExitPlanMode`: одобрение плана — только в панели.
    Plan,
    /// Предложение правила «Разрешать всегда: <шаблон>?» (`board::permit_learn`): не запрос сессии.
    Rule,
    /// Задача потратила бюджет (`board::budget`): «продолжить (+$Y)» — allow, «остановить» — deny.
    Budget,
    /// Отчёт за сутки (`board::digest`): «прочитано» — любой ответ.
    Report,
    /// Карточка «Нужны решения (N)» (`board::decisions`): вопросы владельцу пачкой, ответы — по вопросам.
    Digest,
    /// Запись в Redmine, подготовленная куратором или чатом (`redmine_actions.rs`): allow — записать, deny — отмена.
    Redmine,
    /// Секретный файл (`secret_files.rs`): значения — только в форме панели; deny — отказ.
    Secret,
}

impl ApprovalKind {
    fn of(tool_name: &str) -> ApprovalKind {
        match tool_name {
            "AskUserQuestion" => ApprovalKind::Question,
            "ExitPlanMode" => ApprovalKind::Plan,
            _ => ApprovalKind::Tool,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalState {
    Pending,
    Allowed,
    Denied,
    /// Ответ на вопрос или одобрение плана.
    Answered,
    /// CLI отозвал запрос, сессия закрылась или упала.
    Expired,
}

/// Запрос, который ждёт человека (или уже решён).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: String,
    pub session_id: String,
    pub session_title: String,
    pub project_id: String,
    pub project_name: String,
    pub task_key: Option<String>,
    pub tool_name: String,
    /// Кто ждёт: «Claude», «OpenAI», «Gemini»… — по модели сессии (`models::agent_label`).
    pub agent: String,
    pub kind: ApprovalKind,
    /// Коротко для человека: команда Bash, путь файла, текст вопроса.
    pub summary: String,
    /// Хэш-маршрут к сессии: `#/p/<проект>/t/<задача>?session=<id>`.
    pub url: String,
    pub created_at: String,
    pub state: ApprovalState,
    /// Кто решил: `pc`, `phone`, `ui`, `chat`; `None` — пока ждёт или истёк.
    pub by: Option<String>,
    pub decided_at: Option<String>,
    /// Опасное действие (вердикт `Danger` автономии): в Telegram «Разрешить» — со вторым нажатием.
    #[serde(default)]
    pub danger: bool,
    /// Команда Bash целиком (до 2000 знаков) — для Telegram; наружу не отдаётся.
    #[serde(skip)]
    pub command: String,
    /// Вход инструмента как есть — для Telegram (суть Edit/Write, URL, вопросы с вариантами).
    #[serde(skip)]
    pub input: Value,
    /// Кто спрашивает: «#3 «Название» · Running», «куратор»; пусто — сессия не с доски.
    #[serde(skip)]
    pub origin: String,
    /// Что агент сейчас делает: `description` у Bash или последний итог задачи, одной строкой.
    #[serde(skip)]
    pub doing: String,
    /// Почему спрашивают владельца: вне папки проекта, причина CLI, куратор передал…
    #[serde(skip)]
    pub why: Vec<String>,
    /// Запрос инструмента можно решить «Разрешать всегда» (не опасный, сессия умеет запомнить).
    #[serde(default)]
    pub can_remember: bool,
    /// Что запомнит «Разрешать всегда»: части команды Bash или имя инструмента.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remember_label: Vec<String>,
    #[serde(skip)]
    pub(super) decided_ms: i64,
}

/// «Bash: git push» → «git push»; «вопрос: …» остаётся как есть.
pub(super) fn summary_of(tool_name: &str, what: &str) -> String {
    let s = what.strip_prefix(tool_name).and_then(|rest| rest.strip_prefix(": ")).unwrap_or(what).trim();
    if s.is_empty() {
        tool_name.to_string()
    } else {
        s.to_string()
    }
}

/// Первая непустая строка без лишних пробелов, не длиннее 200 знаков (по слову).
pub fn one_line(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    clip_words(line, 200)
}

/// Не больше `max` знаков; режет по пробелу, если он не слишком далеко, и ставит «…».
pub fn clip_words(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    let cut = match head.rfind(char::is_whitespace) {
        Some(i) if head[..i].chars().count() >= max * 2 / 3 => &head[..i],
        _ => head.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// Почему спрашивают владельца, словами: опасное, путь вне папок сессии, причина CLI, куратор.
pub(super) fn why_of(r: &ApprovalRequest) -> Vec<String> {
    let mut why = Vec::new();
    if r.dangerous {
        why.push("опасное действие — решает только владелец".to_string());
    }
    let text = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    if let Some(p) = text(&r.blocked_path) {
        why.push(format!("путь вне папок проекта: {p}"));
    }
    if let Some(reason) = text(&r.reason) {
        why.push(one_line(&reason));
    }
    if let Some(e) = text(&r.escalated) {
        why.push(e);
    }
    why
}

/// Хэш-маршрут с выбором сессии: фронт разбирает `?session=` (`App.tsx`).
pub fn session_url(url: &str, session_id: &str) -> String {
    format!("{url}?session={session_id}")
}

impl Approval {
    pub fn from_request(r: &ApprovalRequest, project_name: String) -> Approval {
        let kind = ApprovalKind::of(&r.tool_name);
        Approval {
            id: r.request_id.clone(),
            session_id: r.session_id.clone(),
            session_title: r.session_title.clone(),
            project_id: r.project_id.clone(),
            project_name,
            task_key: r.task_key.clone(),
            tool_name: r.tool_name.clone(),
            agent: crate::models::agent_label(r.model.as_deref()).to_string(),
            kind,
            summary: summary_of(&r.tool_name, &r.what),
            url: session_url(&r.url, &r.session_id),
            created_at: iso_now(),
            state: ApprovalState::Pending,
            by: None,
            decided_at: None,
            danger: r.dangerous,
            command: if r.tool_name == "Bash" { r.detail.clone() } else { String::new() },
            input: r.input.clone(),
            origin: String::new(),
            doing: r.input.get("description").and_then(Value::as_str).map(one_line).unwrap_or_default(),
            why: why_of(r),
            can_remember: r.can_remember && !r.dangerous && kind == ApprovalKind::Tool,
            remember_label: r.remember_label.clone(),
            decided_ms: 0,
        }
    }

    /// Откуда запрос по доске проекта: задача #N с названием и фазой или куратор; что делает агент.
    pub fn with_origin(mut self, task: Option<&crate::board::store::Task>, curator: bool) -> Approval {
        if curator {
            self.origin = "куратор".into();
        } else if let Some(t) = task {
            let phase = crate::task_view::status_label(t);
            self.origin = format!("#{} «{}» · {phase}", t.number, t.title.trim());
            if self.doing.is_empty() {
                if let Some(r) = t.last_report.as_deref() {
                    self.doing = one_line(r);
                }
            }
        }
        self
    }

    /// Заголовок уведомления: «Gearsmiths: разрешить Bash?».
    pub fn title(&self) -> String {
        match self.kind {
            ApprovalKind::Tool => format!("{}: разрешить {}?", self.project_name, self.tool_name),
            ApprovalKind::Question => format!("{}: {} спрашивает", self.project_name, self.agent),
            ApprovalKind::Plan => format!("{}: план на одобрение", self.project_name),
            ApprovalKind::Rule => format!("{}: разрешать всегда {}?", self.project_name, self.summary),
            ApprovalKind::Budget => format!("{}: бюджет задачи", self.project_name),
            ApprovalKind::Report => "S.L.V.S.: отчёт за сутки".to_string(),
            ApprovalKind::Digest => format!("{}: {}", self.project_name, self.tool_name),
            ApprovalKind::Redmine => format!("{}: запись в Redmine", self.project_name),
            ApprovalKind::Secret => format!("{}: секретный файл", self.project_name),
        }
    }

    /// Текст уведомления: что именно и в какой сессии.
    pub fn body(&self) -> String {
        let summary = clip_words(&self.summary, 300);
        if self.session_title.is_empty() {
            summary
        } else {
            format!("{summary}\n{}", self.session_title)
        }
    }

    /// Тег уведомления (и на телефоне, и в `sw.js`).
    pub fn tag(&self) -> String {
        format!("approval-{}", self.id)
    }

    pub fn reply_of(&self, already: bool) -> DecideReply {
        DecideReply {
            ok: true,
            already,
            id: self.id.clone(),
            state: self.state,
            by: self.by.clone(),
            at: self.decided_at.clone(),
            error: None,
        }
    }
}

/// Ответ `POST /api/approvals/:id/decide`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecideReply {
    pub ok: bool,
    /// true — запрос уже был решён (или истёк) раньше: этот ответ ничего не изменил.
    pub already: bool,
    pub id: String,
    pub state: ApprovalState,
    pub by: Option<String>,
    pub at: Option<String>,
    /// Действие по карточке не удалось (Redmine отказал): карточка ждёт дальше.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Итог compare-and-set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// Этот вызов решил запрос: ему и отвечать CLI.
    Won(Approval),
    /// Запрос уже решён или истёк.
    Already(Approval),
    NotFound,
}

/// Как решили: кнопки уведомлений и панели.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    AllowAlways,
    Deny,
}

impl Decision {
    pub fn answer(self) -> PermissionAnswer {
        match self {
            Decision::Allow => PermissionAnswer::Allow { remember: None, answers: None, mode: None },
            Decision::AllowAlways => PermissionAnswer::Allow { remember: Some(true), answers: None, mode: None },
            Decision::Deny => PermissionAnswer::Deny { message: None },
        }
    }
}

