//! Кто ведёт память (`Agent`), пункты и план: статусы, блок «[ТВОЙ ПЛАН — приоритет]», выведение плана из текста.

use super::*;

// ---------- кто ----------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Agent {
    Curator,
    Task(String),
    /// Обычный чат проекта: ключ — номер Redmine, ключ задачи проекта или `general` (`chat_plan.rs`).
    Chat(String),
}

impl Agent {
    /// Сессия куратора или агента задачи своей доски, обычный чат проекта (с доской и без) —
    /// `Chat`; служебные сессии — `None`.
    pub fn of(desk: &Desk, s: &SessionState) -> Option<Agent> {
        let native = super::super::native(&desk.config(), &s.project_id);
        if native {
            if let Some(t) = super::super::session::task_of_key(s.task_key.as_deref()) {
                return Some(Agent::Task(t.to_string()));
            }
            if s.coordinator && s.task_key.is_none() && s.title.starts_with("Куратор") {
                return Some(Agent::Curator);
            }
        }
        super::super::chat_plan::key_of(native, s.task_key.as_deref()).map(Agent::Chat)
    }
    pub fn cap(&self) -> usize {
        match self {
            Agent::Curator => CURATOR_CAP,
            Agent::Task(_) => TASK_CAP,
            Agent::Chat(_) => CHAT_CAP,
        }
    }
    pub(super) fn key(&self, pid: &str) -> String {
        match self {
            Agent::Curator => pid.to_string(),
            Agent::Task(t) => format!("{pid}#{t}"),
            Agent::Chat(k) => format!("{pid}@chat:{k}"),
        }
    }
}

pub(super) fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

// ---------- план ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Step {
    pub id: u32,
    pub text: String,
    /// `doing` | `todo` | `waiting` (ждёт владельца или агента — что ждёт, в `note`) | `paused` | `done` | `dropped`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_at: Option<String>,
    /// Пункт ждёт: `owner` — владельца, `#N` или `agent` — агента.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// Вопрос владельцу по этому пункту (не останавливает остальные пункты).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// Ответ владельца на вопрос — в блоке плана, пока куратор не учтёт его (plan_update).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Внешний запуск CI, которого ждёт пункт (`waiting_for: ci`): панель следит за ним сама.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci: Option<CiRun>,
    /// Поля пункта сборки владельца ([`crate::ext::StepExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::StepExt,
}

/// Запуск GitHub Actions, которого ждёт пункт плана (`board/ci_watch.rs` спрашивает его статус).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CiRun {
    /// `owner/name`.
    pub repo: String,
    pub id: u64,
    pub url: String,
    /// Имя workflow (из `gh run view`, когда запуск завершился).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Итог (`success`, `failure`, … или `unknown`, если узнать не вышло); `None` — запуск идёт.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
}

impl CiRun {
    /// Из ссылки `https://github.com/o/r/actions/runs/123[/…]`, `o/r#123` или номера (`repo` проекта).
    pub fn parse(arg: &str, default_repo: Option<&str>) -> anyhow::Result<CiRun> {
        let a = arg.trim();
        let bad = || anyhow::anyhow!("ci_run: a GitHub Actions run URL (https://github.com/owner/repo/actions/runs/123), owner/repo#123 or the run id; got «{}»", store::clip(a, 120));
        let (repo, id) = if let Some(rest) = a.split_once("github.com/").map(|(_, r)| r) {
            let (repo, tail) = rest.split_once("/actions/runs/").ok_or_else(bad)?;
            (repo.to_string(), tail.split(['/', '?', '#']).next().unwrap_or(""))
        } else if let Some((repo, id)) = a.split_once('#') {
            (repo.trim().to_string(), id.trim())
        } else {
            let repo = default_repo.filter(|r| !r.trim().is_empty()).ok_or_else(|| anyhow::anyhow!("ci_run: the project has no GitHub repository — pass the run URL or owner/repo#id"))?;
            (repo.trim().to_string(), a)
        };
        let id: u64 = id.parse().map_err(|_| bad())?;
        let mut parts = repo.split('/');
        let ok = matches!((parts.next(), parts.next(), parts.next()), (Some(o), Some(n), None) if !o.is_empty() && !n.is_empty());
        if !ok || repo.contains(char::is_whitespace) {
            return Err(bad());
        }
        let url = format!("https://github.com/{repo}/actions/runs/{id}");
        Ok(CiRun { repo, id, url, name: None, conclusion: None })
    }
    /// Запуск ещё идёт — панель следит.
    pub fn watched(&self) -> bool {
        self.conclusion.is_none()
    }
}

impl Step {
    pub(super) fn active(&self) -> bool {
        !matches!(self.status.as_str(), "done" | "dropped")
    }
    /// Ждёт других (владельца, агента): куратор сам по нему не продолжает.
    pub fn waiting(&self) -> bool {
        self.status == "waiting"
    }
    /// Ждёт внешний запуск CI, который ещё идёт (за ним следит панель).
    pub fn waits_ci(&self) -> bool {
        self.waiting() && self.ci.as_ref().is_some_and(CiRun::watched)
    }
}

pub(super) fn mark(status: &str) -> &'static str {
    match status {
        "done" => "✓",
        "doing" => "●",
        "paused" => "⏸",
        "waiting" => "⏳",
        "dropped" => "✗",
        _ => "○",
    }
}

pub(super) fn norm_status(s: &str) -> Option<&'static str> {
    Some(match s.trim().to_lowercase().as_str() {
        "done" | "✓" | "готово" | "completed" => "done",
        "doing" | "●" | "in_progress" | "current" | "сейчас" => "doing",
        "todo" | "○" | "pending" | "дальше" => "todo",
        "paused" | "⏸" | "отложено" | "pause" => "paused",
        "dropped" | "✗" | "снято" | "cancelled" | "canceled" => "dropped",
        "waiting" | "⏳" | "ждём" | "ждем" | "blocked" | "wait" => "waiting",
        _ => return None,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Plan {
    pub goal: String,
    pub steps: Vec<Step>,
    /// Сделанные пункты: вне плана и вне предела, последние `DONE_KEEP` — для истории.
    pub archive: Vec<Step>,
    pub next_id: u32,
    pub updated_at: Option<String>,
    pub updated_by: Option<String>,
}

impl Plan {
    pub fn active(&self) -> Vec<&Step> {
        self.steps.iter().filter(|s| s.active()).collect()
    }
    /// Текущий пункт: первый «сейчас», иначе первый «дальше».
    pub fn current(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.status == "doing").or_else(|| self.steps.iter().find(|s| s.status == "todo"))
    }
    /// Сделанные (архив и ещё не убранные) и активные — для доли выполненного.
    pub fn counted(&self) -> Vec<&Step> {
        self.archive.iter().chain(self.steps.iter().filter(|s| s.status != "dropped")).collect()
    }
    pub(super) fn done(&self) -> Vec<&Step> {
        self.archive.iter().chain(self.steps.iter().filter(|s| s.status == "done")).collect()
    }
    /// Ни пунктов, ни истории.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.archive.is_empty()
    }
    /// «План: 3/7 · Довести PR #350 до слияния» — для шапки чата и заметок.
    pub fn line(&self) -> Option<String> {
        let done = self.done().len();
        let active = self.active();
        let total = done + active.len();
        if total == 0 {
            return None;
        }
        Some(match self.current() {
            Some(c) => {
                let pos = done + active.iter().position(|s| s.id == c.id).map(|p| p + 1).unwrap_or(1);
                format!("План: {pos}/{total} · {}", store::clip(&c.text, 120))
            }
            None => format!("План: всё сделано ({done}/{total})"),
        })
    }
    pub(super) fn fresh_id(&mut self) -> u32 {
        let max = self.steps.iter().chain(self.archive.iter()).map(|s| s.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(max) + 1;
        self.next_id
    }
    /// Сделанные пункты уходят из плана в архив (место — новым), снятые — совсем.
    pub fn archive_done(&mut self) {
        let (done, rest): (Vec<Step>, Vec<Step>) = std::mem::take(&mut self.steps).into_iter().partition(|s| s.status == "done");
        self.steps = rest.into_iter().filter(|s| s.status != "dropped").collect();
        for mut s in done {
            if s.done_at.is_none() {
                s.done_at = Some(store::now());
            }
            s.waiting_for = None;
            s.question = None;
            s.answer = None;
            s.ci = None;
            self.archive.push(s);
        }
        if self.archive.len() > DONE_KEEP {
            let cut = self.archive.len() - DONE_KEEP;
            self.archive.drain(..cut);
        }
        if !self.steps.iter().any(|s| s.status == "doing") {
            if let Some(n) = self.steps.iter_mut().find(|s| s.status == "todo") {
                n.status = "doing".into();
            }
        }
    }
    /// Блок в начало хода: цель, сколько сделано (свёрнуто), активные направления, текущее, правило.
    pub fn block(&self, agent: &Agent) -> String {
        let mut out = vec![PLAN_OPEN.to_string()];
        if matches!(agent, Agent::Chat(_)) && self.active().is_empty() {
            // Обычный чат без открытых пунктов: короткая подсказка, без правила разбора сообщений.
            out.push(format!(
                "No open items. For work longer than a couple of turns, first record its directions (plan_set, up to {} items): the owner sees and edits the plan. A quick question — just answer.",
                agent.cap()
            ));
            out.push(PLAN_CLOSE.into());
            return out.join("\n");
        }
        if self.active().is_empty() && self.is_empty() {
            out.push(format!(
                "No plan. If the work takes more than one turn, first record the directions (plan_set: up to {} task- or milestone-level items, not commands), then act.",
                agent.cap()
            ));
        } else {
            let done = self.done();
            if !self.goal.trim().is_empty() {
                out.push(format!("Goal: {}", store::clip(self.goal.trim(), 300)));
                // Все пункты сделаны — цель устарела: куратор ставит новую (plan_set goal) или убирает.
                if *agent == Agent::Curator && self.active().is_empty() && !done.is_empty() {
                    out.push("All items are done, so this goal is stale: set the current goal with plan_set(goal: …).".into());
                }
            }
            if let Some(last) = done.last() {
                out.push(format!("Done: {} (last: «{}»)", done.len(), store::clip(&last.text, 100)));
            }
            let cur = self.current().map(|c| c.id);
            for s in self.active().into_iter().take(12) {
                let mut l = format!("{} [{}] {}", mark(&s.status), s.id, store::clip(&s.text, 240));
                l.push_str(&crate::ext::step_suffix(&s.ext));
                if let Some(n) = s.note.as_deref().filter(|n| !n.trim().is_empty()) {
                    l.push_str(&format!(" — {}", store::clip(n.trim(), 160)));
                }
                if s.waiting() {
                    let who = match (&s.ci, s.waiting_for.as_deref()) {
                        (Some(c), _) => match &c.conclusion {
                            None => format!("CI run {}#{} — the panel watches it and posts the result", c.repo, c.id),
                            Some(r) => format!("CI run {}#{} — finished: {r}, update the item", c.repo, c.id),
                        },
                        (None, Some("owner") | None) => "owner".to_string(),
                        (None, Some(w)) => w.to_string(),
                    };
                    l.push_str(&format!(" (waiting for {who}{})", s.question.as_deref().map(|q| format!(": «{}»", store::clip(q, 160))).unwrap_or_default()));
                }
                if let Some(a) = s.answer.as_deref() {
                    l.push_str(&format!(" — answer received: «{}» (apply it and update the item)", store::clip(a, 300)));
                }
                if Some(s.id) == cur {
                    l.push_str("   ← now");
                }
                out.push(l);
            }
            match self.current() {
                Some(c) => {
                    let why = c.why.as_deref().filter(|w| !w.trim().is_empty()).map(|w| format!(" (why: {})", store::clip(w.trim(), 160))).unwrap_or_default();
                    let total = self.done().len() + self.active().len();
                    let pos = self.done().len() + self.active().iter().position(|s| s.id == c.id).map(|p| p + 1).unwrap_or(1);
                    out.push(format!("Now: [{}] {}{why}. Item {pos}/{total}.", c.id, store::clip(&c.text, 160)));
                }
                None => out.push("All plan items are done and moved to «Сделано»: new work means new items (plan_insert or plan_set).".into()),
            }
        }
        out.push(CLASSIFY_RULE.into());
        out.push(PLAN_CLOSE.into());
        out.join("\n")
    }
}

/// Пункт похож на одно действие, а не на направление работы: почему (для отказа `plan_insert`).
pub fn trivial(text: &str) -> Option<&'static str> {
    let t = text.trim();
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.len() < 4 {
        return Some("too short — describe the outcome the work is for");
    }
    if t.contains('`') {
        return Some("looks like a command");
    }
    let first = words[0].trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    const COMMANDS: [&str; 16] = ["cargo", "git", "npm", "yarn", "pnpm", "ls", "cat", "grep", "rg", "make", "python", "python3", "bash", "sh", "cd", "curl"];
    if COMMANDS.contains(&first.as_str()) {
        return Some("looks like a command");
    }
    const VERBS: [&str; 22] = [
        "запустить", "запусти", "выполнить", "выполни", "прочитать", "прочитай", "открыть", "открой", "посмотреть", "посмотри", "закоммитить", "закоммить",
        "запушить", "скопировать", "удалить", "run", "execute", "read", "open", "check", "commit", "view",
    ];
    let pathish = t.contains('/') || t.contains("--") || [".rs", ".ts", ".tsx", ".md", ".json", ".toml", ".py", ".sh", ".gd"].iter().any(|e| t.contains(e));
    if VERBS.contains(&first.as_str()) && (pathish || words.len() <= 5) {
        return Some("looks like a single action");
    }
    if t.to_lowercase().starts_with("сделать коммит") {
        return Some("looks like a single action");
    }
    None
}

/// Пункты списка из текста плана (ответ фазы Planning): нумерованные и маркированные строки
/// верхнего уровня, без разметки, без банальных шагов (`trivial`), без повторов, не больше `cap`.
pub fn derive_steps(text: &str, cap: usize) -> Vec<String> {
    let mut items: Vec<(usize, String)> = Vec::new();
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let indent = line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
        let t = line.trim();
        let rest = if let Some(r) = ["- ", "* ", "• ", "+ ", "– ", "— "].iter().find_map(|m| t.strip_prefix(m)) {
            r
        } else {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 || digits > 3 {
                continue;
            }
            match t[digits..].strip_prefix(". ").or_else(|| t[digits..].strip_prefix(") ")) {
                Some(r) => r,
                None => continue,
            }
        };
        let rest = rest.trim().trim_start_matches("[ ]").trim_start_matches("[x]").replace("**", "").replace("__", "");
        let rest = rest.trim().trim_end_matches([':', ';', '.']).trim();
        if !rest.is_empty() {
            items.push((indent, rest.to_string()));
        }
    }
    let Some(top) = items.iter().map(|(i, _)| *i).min() else { return vec![] };
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|(i, _)| *i == top)
        .map(|(_, t)| store::clip(&t, 200))
        .filter(|t| trivial(t).is_none())
        .filter(|t| seen.insert(t.to_lowercase()))
        .take(cap)
        .collect()
}

/// Ход фазы Planning закончился, а плана в памяти агента нет: план из пунктов ответа (первый —
/// «сейчас»), `updated_by: board`. `Some(n)` — записано n пунктов.
pub fn derive_plan_if_missing(desk: &Desk, pid: &str, agent: &Agent, text: &str) -> Option<usize> {
    if !desk.config().board.memory.enabled || !desk.board.memory.get(pid, agent).plan.is_empty() {
        return None;
    }
    let steps = derive_steps(text, agent.cap());
    if steps.is_empty() {
        return None;
    }
    desk.board.memory.update(pid, agent, |m| {
        if !m.plan.is_empty() {
            return None;
        }
        for (i, text) in steps.iter().enumerate() {
            let id = m.plan.fresh_id();
            let status = if i == 0 { "doing" } else { "todo" };
            m.plan.steps.push(Step { id, text: text.clone(), status: status.into(), ..Step::default() });
        }
        m.plan.updated_at = Some(store::now());
        m.plan.updated_by = Some("board".into());
        Some(steps.len())
    })
}

/// Строка плана агента задачи для карточки доски: «2/5 · текущий пункт» (без «План: »).
pub fn card_line(desk: &Desk, pid: &str, task: &str) -> Option<String> {
    let line = desk.board.memory.with(pid, &Agent::Task(task.to_string()), |m| m.plan.line())?;
    Some(line.strip_prefix("План: ").unwrap_or(&line).to_string())
}

pub(super) fn reject_trivial(text: &str) -> anyhow::Result<()> {
    if let Some(why) = trivial(text) {
        bail!(
            "This is a step, not a direction: «{}» ({why}). The plan holds work directions — task- or milestone-level outcomes («Починить зависание доски на сортировке», «Довести PR #350 до слияния»); keep small steps in TodoWrite. Merge it into a direction (plan_update).",
            store::clip(text.trim(), 120)
        );
    }
    Ok(())
}
