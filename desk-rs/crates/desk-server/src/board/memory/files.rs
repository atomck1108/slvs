//! Файлы памяти: `Memory`, `MemoryStore` и разделы записок (разбор, вывод, журнал доски).

use super::*;

// ---------- память агента ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OwnerMsg {
    pub at: String,
    pub text: String,
    pub answered: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Memory {
    pub plan: Plan,
    /// Разрывы, после которых ещё не было передачи дел (причины).
    pub handoff: Vec<String>,
    /// Ходов подряд без обновления плана или состояния агентом.
    pub turns_since_update: u32,
    pub owner: Vec<OwnerMsg>,
    pub state_updated_at: Option<String>,
    pub state_updated_by: Option<String>,
    pub last_handoff_at: Option<String>,
    pub handoffs: u64,
    pub checkpoint_at: Option<String>,
    pub checkpoint_error: Option<String>,
    /// Последнее сжатие записок моделью (`compact.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compacted_at: Option<String>,
    /// Активный режим куратора (`autopilot.rs`).
    pub auto: super::super::autopilot::AutoState,
    /// Предыдущие части разговора куратора (id разговоров Claude Code), последняя — в конце.
    pub parts: Vec<String>,
    /// `plan.next_id` на момент последней очистки контекста: выполненный план чистит контекст один раз,
    /// пока в нём не появились новые пункты.
    pub cleared_plan_next_id: Option<u32>,
    /// Выжимка прежнего разговора для ближайшей передачи дел (`attach_turns`); снимается с ней.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns_digest: Option<String>,
    /// Прежний разговор, который читает `read_history` по умолчанию.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_ref: Option<HistoryRef>,
}

/// Прежний разговор агента: id разговора Claude Code и папка, где он шёл.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryRef {
    pub sdk: String,
    pub cwd: String,
}

/// Хранилище: кэш в памяти, запись атомарная.
pub struct MemoryStore {
    root: PathBuf,
    cache: Mutex<HashMap<String, Memory>>,
    state_lock: Mutex<()>,
}

impl MemoryStore {
    /// `root` — `DATA_DIR/projects`.
    pub fn new(root: &Path) -> MemoryStore {
        MemoryStore { root: root.to_path_buf(), cache: Mutex::new(HashMap::new()), state_lock: Mutex::new(()) }
    }
    fn dir(&self, pid: &str, agent: &Agent) -> PathBuf {
        match agent {
            Agent::Curator => self.root.join(safe(pid)),
            Agent::Task(t) => self.root.join(safe(pid)).join("tasks").join(safe(t)),
            Agent::Chat(k) => self.root.join(safe(pid)).join("chats").join(safe(k)),
        }
    }
    pub fn mem_path(&self, pid: &str, agent: &Agent) -> PathBuf {
        self.dir(pid, agent).join(if *agent == Agent::Curator { "curator-memory.json" } else { "memory.json" })
    }
    pub fn state_path(&self, pid: &str, agent: &Agent) -> PathBuf {
        self.dir(pid, agent).join(if *agent == Agent::Curator { "curator-state.md" } else { "state.md" })
    }
    pub fn get(&self, pid: &str, agent: &Agent) -> Memory {
        self.with(pid, agent, Memory::clone)
    }
    /// Прочитать память под замком кэша, без копии (замыкание не должно трогать `MemoryStore`).
    pub fn with<R>(&self, pid: &str, agent: &Agent, f: impl FnOnce(&Memory) -> R) -> R {
        let key = agent.key(pid);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let m = cache.entry(key).or_insert_with(|| std::fs::read_to_string(self.mem_path(pid, agent)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
        f(m)
    }
    pub fn update<R>(&self, pid: &str, agent: &Agent, f: impl FnOnce(&mut Memory) -> R) -> R {
        let mut m = self.get(pid, agent);
        let before = m.clone();
        let r = f(&mut m);
        if m != before {
            let path = self.mem_path(pid, agent);
            if let Err(e) = write_atomic(&path, &serde_json::to_string_pretty(&m).unwrap_or_default()) {
                tracing::warn!("память {}: {e:#}", path.display());
            }
            self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(agent.key(pid), m);
        }
        r
    }
    /// Текст состояния (пустой шаблон, если файла нет).
    pub fn state(&self, pid: &str, agent: &Agent) -> String {
        // Через разбор: прежние русские заголовки разделов приходят уже английскими.
        std::fs::read_to_string(self.state_path(pid, agent)).map(|t| render(&parse(&t))).unwrap_or_else(|_| render(&[]))
    }
    pub fn has_state(&self, pid: &str, agent: &Agent) -> bool {
        parse(&self.state(pid, agent)).iter().any(|(_, b)| !b.trim().is_empty())
    }
    /// Записать состояние целиком; `by` — кто (curator, agent, owner, checkpoint, board).
    pub fn set_state(&self, pid: &str, agent: &Agent, text: &str, by: &str) -> anyhow::Result<()> {
        {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            write_atomic(&self.state_path(pid, agent), &render(&parse(text)))?;
        }
        self.update(pid, agent, |m| {
            m.state_updated_at = Some(store::now());
            m.state_updated_by = Some(by.to_string());
        });
        Ok(())
    }
    /// Изменить раздел состояния под замком (чтение и запись — одним шагом).
    pub(crate) fn edit_state<R>(&self, pid: &str, agent: &Agent, by: Option<&str>, f: impl FnOnce(&mut Vec<(String, String)>) -> R) -> anyhow::Result<R> {
        let r = {
            let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut secs = parse(&std::fs::read_to_string(self.state_path(pid, agent)).unwrap_or_default());
            let r = f(&mut secs);
            write_atomic(&self.state_path(pid, agent), &render(&secs))?;
            r
        };
        if let Some(by) = by {
            self.update(pid, agent, |m| {
                m.state_updated_at = Some(store::now());
                m.state_updated_by = Some(by.to_string());
            });
        }
        Ok(r)
    }
    /// Архив записок: что вычистило сжатие и записки задачи, ушедшей в Done. Лежит рядом с записками.
    pub fn archive_path(&self, pid: &str, agent: &Agent) -> PathBuf {
        self.dir(pid, agent).join(if *agent == Agent::Curator { "curator-state-archive.md" } else { "state-archive.md" })
    }
    pub fn archive(&self, pid: &str, agent: &Agent) -> String {
        std::fs::read_to_string(self.archive_path(pid, agent)).unwrap_or_default()
    }
    /// Дописать в архив запись с датой и поводом `why`; самые старые записи сверх [`ARCHIVE_MAX`]
    /// уходят. Не звать под `edit_state` (тот же замок).
    pub fn add_archive(&self, pid: &str, agent: &Agent, why: &str, text: &str) -> anyhow::Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let _g = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        let old = self.archive(pid, agent);
        let entry = format!("{ARCHIVE_ENTRY}{} — {why}\n{text}\n", chrono::Local::now().format("%d.%m.%Y %H:%M"));
        let all = if old.trim().is_empty() { entry } else { format!("{}\n\n{entry}", old.trim_end()) };
        write_atomic(&self.archive_path(pid, agent), &cap_archive(&all, ARCHIVE_MAX))
    }
    /// Задача ушла в Done: её записки — в архив рядом (`get_state(section: "archive")`, если задачу
    /// вернут в работу), сами записки и разовое (сообщения владельца, выжимка, поводы передачи дел)
    /// снимаются; план остаётся — его показывает панель. `true` — записки были.
    pub fn archive_task(&self, pid: &str, task: &str) -> anyhow::Result<bool> {
        let a = Agent::Task(task.to_string());
        let path = self.state_path(pid, &a);
        let body = parse(&std::fs::read_to_string(&path).unwrap_or_default())
            .into_iter()
            .filter(|(_, b)| !b.trim().is_empty())
            .map(|(h, b)| format!("### {h}\n{b}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.add_archive(pid, &a, "задача ушла в Done", &body)?;
        let _ = std::fs::remove_file(&path);
        self.update(pid, &a, |m| {
            m.owner.clear();
            m.turns_digest = None;
            m.handoff.clear();
        });
        Ok(!body.is_empty())
    }
    /// Удалить память задачи (задача удалена с доски).
    pub fn forget_task(&self, pid: &str, task: &str) {
        let a = Agent::Task(task.to_string());
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).remove(&a.key(pid));
        let _ = std::fs::remove_dir_all(self.dir(pid, &a));
    }
}

/// Начало записи архива записок (дальше — дата и повод).
const ARCHIVE_ENTRY: &str = "## ";

/// Архив не длиннее `max`: целые записи с начала (самые старые) уходят; одна запись длиннее
/// `max` — от неё хвост по строкам.
pub fn cap_archive(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return format!("{text}\n");
    }
    let mut entries: Vec<String> = Vec::new();
    for line in text.lines() {
        match entries.last_mut() {
            Some(e) if !line.starts_with(ARCHIVE_ENTRY) => {
                e.push('\n');
                e.push_str(line);
            }
            _ => entries.push(line.to_string()),
        }
    }
    let len = |es: &[String]| es.iter().map(|e| e.trim().chars().count() + 2).sum::<usize>();
    while entries.len() > 1 && len(&entries) > max {
        entries.remove(0);
    }
    let out = entries.iter().map(|e| e.trim()).collect::<Vec<_>>().join("\n\n");
    format!("{}\n", clip_lines_tail(&out, max).0)
}

fn write_atomic(path: &Path, text: &str) -> anyhow::Result<()> {
    Ok(crate::util::write_atomic(path, text)?)
}

// ---------- состояние: разделы ----------

/// (ключ, заголовок) разделов состояния по порядку. Записки читают только модели (и перечитывают
/// на каждой передаче дел), поэтому заголовки и текст — по-английски; раздел «О хозяине»
/// (`companion::owner`) владелец читает и правит в панели — он русский и сюда не входит.
pub const SECTIONS: [(&str, &str); 6] = [
    ("goal", "Owner's goal and tasks"),
    ("decisions", "Decisions and agreements"),
    ("waiting", "Waiting for"),
    ("next", "Next step"),
    ("facts", "Important facts and paths"),
    ("journal", JOURNAL),
];
/// Раздел журнала доски: его ведёт панель ([`journal`]).
pub const JOURNAL: &str = "Board journal";
/// Прежние русские заголовки (записки до перехода на английский): при чтении становятся новыми.
const LEGACY_SECTIONS: [(&str, &str); 6] = [
    ("goal", "Цель и задачи владельца"),
    ("decisions", "Решения и договорённости"),
    ("waiting", "Что ждём"),
    ("next", "Следующий шаг"),
    ("facts", "Важные факты и пути"),
    ("journal", "Журнал доски"),
];

/// Заголовок раздела в нынешнем виде: прежний русский — английский по ключу, прочие как есть.
fn canonical_heading(h: &str) -> String {
    let h = h.trim();
    LEGACY_SECTIONS
        .iter()
        .find(|(_, old)| old.to_lowercase() == h.to_lowercase())
        .and_then(|(k, _)| SECTIONS.iter().find(|(nk, _)| nk == k))
        .map(|(_, t)| t.to_string())
        .unwrap_or_else(|| h.to_string())
}
const SECTION_MAX: usize = 4000;

/// Разделы `## …` текста (без шапки). Порядок: известные по [`SECTIONS`], потом свои.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            out.push((canonical_heading(h), String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    for (_, b) in out.iter_mut() {
        *b = b.trim().to_string();
    }
    out
}

pub fn render(secs: &[(String, String)]) -> String {
    let mut s = String::from("# State\n");
    let find = |t: &str| secs.iter().find(|(h, _)| h.eq_ignore_ascii_case(t)).map(|(_, b)| b.as_str()).unwrap_or("");
    for (_, title) in SECTIONS {
        s.push_str(&format!("\n## {title}\n{}\n", find(title)));
    }
    for (h, b) in secs.iter().filter(|(h, _)| !SECTIONS.iter().any(|(_, t)| t.eq_ignore_ascii_case(h))) {
        s.push_str(&format!("\n## {h}\n{b}\n"));
    }
    s
}

/// Заголовок раздела по ключу (`goal`), заголовку или его началу («goal», «decis»); прежние русские
/// заголовки и их начала («цель», «решения») тоже подходят.
pub fn section_title(name: &str) -> Option<&'static str> {
    // «owner» — раздел о хозяине (`companion::owner`), а не начало «Owner's goal…».
    if crate::companion::owner::is_section(name) {
        return None;
    }
    let n = name.trim().to_lowercase();
    let hit = |(k, t): &(&str, &str)| *k == n || t.to_lowercase() == n || (n.chars().count() >= 3 && t.to_lowercase().starts_with(&n));
    let key = SECTIONS.iter().find(|x| hit(x)).or_else(|| LEGACY_SECTIONS.iter().find(|x| hit(x))).map(|(k, _)| *k)?;
    SECTIONS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t)
}

/// Записать раздел (`append` — дописать в конец); сверх [`SECTION_MAX`] срезаются самые старые
/// строки целиком. Возвращает срезанное (для архива записок), пустое — ничего не срезано.
pub(super) fn set_section(secs: &mut Vec<(String, String)>, title: &str, content: &str, append: bool) -> String {
    let content = content.trim();
    let (body, dropped) = match secs.iter().find(|(h, _)| h.eq_ignore_ascii_case(title)) {
        Some((_, b)) if append && !b.trim().is_empty() => clip_lines_tail(&format!("{}\n{content}", b.trim()), SECTION_MAX),
        _ => clip_lines_tail(content, SECTION_MAX),
    };
    match secs.iter_mut().find(|(h, _)| h.eq_ignore_ascii_case(title)) {
        Some((_, b)) => *b = body,
        None => secs.push((title.to_string(), body)),
    }
    dropped
}

/// Самые свежие строки `s` (хвост) не длиннее `max` символов, по границе строки; `(оставлено, срезано)`.
/// Последняя строка длиннее `max` — от неё хвост с «…» в начале (иначе не осталось бы ничего).
pub fn clip_lines_tail(s: &str, max: usize) -> (String, String) {
    let s = s.trim();
    if s.chars().count() <= max {
        return (s.to_string(), String::new());
    }
    let lines: Vec<&str> = s.lines().collect();
    let (mut used, mut start) = (0usize, lines.len());
    while start > 0 {
        let n = lines[start - 1].chars().count() + usize::from(start < lines.len());
        if used + n > max {
            break;
        }
        used += n;
        start -= 1;
    }
    if start == lines.len() {
        let last = lines[start - 1];
        let tail: String = last.chars().skip(last.chars().count() + 1 - max.max(1)).collect();
        // В срезанное — вся строка: её начало иначе пропало бы молча.
        return (format!("…{tail}"), lines.join("\n"));
    }
    (lines[start..].join("\n").trim().to_string(), lines[..start].join("\n").trim().to_string())
}

/// Последние `max` символов (у журнала важен хвост).
pub(super) fn clip_tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        s.chars().skip(n - max).collect()
    }
}

pub(super) fn hhmm(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.with_timezone(&chrono::Local).format("%d.%m %H:%M").to_string()).unwrap_or_else(|_| iso.to_string())
}

/// Строка в «Журнал доски» куратора (старые срезаются).
pub fn journal(desk: &Desk, pid: &str, line: &str) {
    let stamp = chrono::Local::now().format("%d.%m %H:%M");
    let line = store::clip(&line.replace('\n', " "), 300);
    let _ = desk.board.memory.edit_state(pid, &Agent::Curator, None, |secs| {
        let title = JOURNAL;
        let old = secs.iter().find(|(h, _)| h == title).map(|(_, b)| b.clone()).unwrap_or_default();
        let mut lines: Vec<String> = old.lines().filter(|l| !l.trim().is_empty()).map(String::from).collect();
        lines.push(format!("- {stamp} {line}"));
        let n = lines.len();
        if n > JOURNAL_LINES {
            lines.drain(..n - JOURNAL_LINES);
        }
        // Журнал ограничен числом строк (JOURNAL_LINES), его старые строки не архивируются.
        let _ = set_section(secs, title, &lines.join("\n"), false);
    });
}
