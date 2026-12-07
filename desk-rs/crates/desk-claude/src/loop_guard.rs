//! Защита от петли: модель в одном ходе повторяет одно и то же — тот же вызов инструмента, тот же
//! текст или получает пустые результаты подряд. Так выглядит модель, которая не видит результатов
//! инструментов (перевод `tool_result` в шлюзе, не-Anthropic маршрут): она снова и снова запускает
//! ту же команду и пишет тот же абзац.
//!
//! [`LoopGuard`] живёт один ход. Сессия (`session.rs`) кормит его вызовами, текстами и результатами;
//! с [`ALERT_AT`] повторов показывается полоса, с `loopGuard.autoInterruptAt` (по умолчанию 5,
//! 0 — выключено) ход прерывается, а запись на доску до конца хода блокируется.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// С какого повтора показывать полосу.
pub const ALERT_AT: usize = 3;
/// Прерывать ход с этого повтора по умолчанию.
pub const DEFAULT_AUTO_INTERRUPT_AT: usize = 5;
/// Порог похожести (коэффициент Жаккара) для «почти одинаковых».
pub const SIMILAR: f64 = 0.8;
/// Текст короче стольких слов («готово», «done») не сравнивается.
const MIN_TEXT_WORDS: usize = 5;
/// Инструменты, после которых повтор той же проверки — нормальный цикл «правка → тест».
const EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
/// Инструменты, которые повторяются по делу: список задач (весь список заново при каждой отметке),
/// опрос фоновых команд и доски. Их повтор не петля — не считаются.
const REPEATABLE_TOOLS: &[&str] = &[
    "TodoWrite",
    "TaskCreate",
    "TaskUpdate",
    "TaskList",
    "TaskGet",
    "TaskOutput",
    "TaskStop",
    "BashOutput",
    "KillShell",
    "Monitor",
    "ScheduleWakeup",
];
/// Запись на свою доску S.L.V.S. (`mcp__slvs__…`): задачи и сообщения агентам.
pub const SLVS_WRITE: &[&str] = &[
    "send_to_task", "move_task", "create_task", "delete_task", "start_task", "cancel_task", "message_peer", "ask_curator", "report",
];

/// `loopGuard` в конфиге панели.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopGuardConfig {
    /// С какого повтора прерывать ход; 0 — не прерывать (полоса всё равно будет).
    pub auto_interrupt_at: usize,
}

impl Default for LoopGuardConfig {
    fn default() -> Self {
        Self { auto_interrupt_at: DEFAULT_AUTO_INTERRUPT_AT }
    }
}

impl LoopGuardConfig {
    /// `{ "autoInterruptAt": 5 }`; нет ключа или не число — по умолчанию.
    pub fn from_config(v: &Value) -> Self {
        let auto = v.get("autoInterruptAt").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(DEFAULT_AUTO_INTERRUPT_AT);
        Self { auto_interrupt_at: auto }
    }
}

/// Запись на доску (`mcp__slvs__send_to_task` и т. п.).
pub fn is_board_write(tool: &str) -> bool {
    tool.strip_prefix("mcp__slvs__").is_some_and(|t| SLVS_WRITE.contains(&t))
}

/// Команда без мелочей, которыми модель «меняет» повтор: пробелы, хвосты `|| true`, `2>&1`, `| tail -n 20`.
pub fn normalize_command(cmd: &str) -> String {
    let mut s = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    static TAILS: std::sync::OnceLock<Vec<regex::Regex>> = std::sync::OnceLock::new();
    let tails = TAILS.get_or_init(|| {
        [r"\|\|\s*(true|:)$", r";\s*(true|:)$", r"\d?>&\d$", r"\d?>\s*/dev/null$", r"\|\s*(head|tail)(\s+-n)?(\s+-?\d+)?$", r";$"]
            .iter()
            .map(|p| regex::Regex::new(p).expect("regex"))
            .collect()
    });
    loop {
        let before = s.len();
        for re in tails {
            s = re.replace(&s, "").trim_end().to_string();
        }
        if s.len() == before {
            break;
        }
    }
    s
}

/// Ключ вызова: имя и вход; у команд — нормализованная команда.
pub fn tool_key(name: &str, input: &Value) -> String {
    match input.get("command").and_then(Value::as_str) {
        Some(cmd) => format!("{name}: {}", normalize_command(cmd)),
        None => format!("{name}: {}", input.to_string().split_whitespace().collect::<Vec<_>>().join(" ")),
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || "-_./".contains(c)))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Шинглы по `k` слов; текст короче — одним шинглом.
pub fn shingles(text: &str, k: usize) -> HashSet<String> {
    let w = words(text);
    if w.len() <= k {
        return std::iter::once(w.join(" ")).filter(|s| !s.is_empty()).collect();
    }
    w.windows(k).map(|x| x.join(" ")).collect()
}

/// Коэффициент Жаккара двух множеств; оба пустые — 1.
pub fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    inter as f64 / union as f64
}

/// Тексты почти одинаковы (шинглы по 3 слова, Жаккар выше [`SIMILAR`]).
pub fn similar_text(a: &str, b: &str) -> bool {
    jaccard(&shingles(a, 3), &shingles(b, 3)) > SIMILAR
}

/// Команда Bash меняет файлы (`sed -i`, перенаправление в файл, `tee`, `patch`, `git apply` и т. п.):
/// как правка через Edit — после неё тот же тест не петля.
pub fn writes_files(cmd: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static REDIRECT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"\bsed\b[^|;&]*\s-[a-zA-Z]*i|\bperl\b[^|;&]*\s-[a-zA-Z]*i|\btee\b|\bpatch\b|\bgit\s+(apply|am|checkout|restore|stash|merge|pull|rebase|cherry-pick|switch|reset)\b|\b(cp|mv|install)\s",
        )
        .expect("regex")
    });
    if re.is_match(cmd) {
        return true;
    }
    // `> файл` и `>> файл`, кроме `2>&1` и `/dev/null`.
    let redirect = REDIRECT.get_or_init(|| regex::Regex::new(r"(^|[^0-9&>])>>?\s*([^\s&>|;]+)").expect("regex"));
    redirect.captures_iter(cmd).any(|c| c.get(2).is_some_and(|t| !t.as_str().starts_with("/dev/")))
}

/// Вызовы почти одинаковы: тот же ключ или те же слова (Жаккар по словам выше [`SIMILAR`]).
pub fn similar_call(a: &str, b: &str) -> bool {
    a == b || jaccard(&shingles(a, 1), &shingles(b, 1)) > SIMILAR
}

/// Что повторяется.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopKind {
    /// Тот же (почти) вызов инструмента.
    Tool,
    /// Тот же (почти) текст ответа подряд.
    Text,
    /// Пустые результаты инструментов подряд.
    Empty,
}

impl LoopKind {
    pub fn label(self) -> &'static str {
        match self {
            LoopKind::Tool => "один и тот же вызов",
            LoopKind::Text => "один и тот же текст",
            LoopKind::Empty => "пустые результаты инструментов",
        }
    }
}

/// Сработка: вид, сколько раз и что именно (коротко).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: LoopKind,
    pub count: usize,
    pub what: String,
}

struct Call {
    key: String,
    count: usize,
}

/// Счётчики одного хода.
#[derive(Default)]
pub struct LoopGuard {
    calls: Vec<Call>,
    last_text: Option<String>,
    text_streak: usize,
    empty_streak: usize,
}

fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 160 {
        format!("{}…", one.chars().take(160).collect::<String>())
    } else {
        one
    }
}

impl LoopGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Вызов инструмента. Правка файла сбрасывает счёт вызовов: «правка → тот же тест» — не петля.
    pub fn on_tool_call(&mut self, name: &str, input: &Value) -> Option<Hit> {
        let command = input.get("command").and_then(Value::as_str);
        if EDIT_TOOLS.contains(&name) || command.is_some_and(writes_files) {
            self.calls.clear();
            return None;
        }
        if REPEATABLE_TOOLS.contains(&name) {
            return None;
        }
        let key = tool_key(name, input);
        // Похожесть по словам — только у команд: у JSON-входа (Grep, Read, MCP) смена одного слова
        // (шаблон поиска, файл) при тех же опциях — уже другой вызов.
        let same = |c: &Call| if command.is_some() { similar_call(&c.key, &key) } else { c.key == key };
        let count = match self.calls.iter_mut().find(|c| same(c)) {
            Some(c) => {
                c.count += 1;
                c.key = key.clone();
                c.count
            }
            None => {
                self.calls.push(Call { key: key.clone(), count: 1 });
                1
            }
        };
        (count >= ALERT_AT).then(|| Hit { kind: LoopKind::Tool, count, what: short(&key) })
    }

    /// Текст ответа (верхнего уровня). Короткие тексты не считаются и серию не рвут.
    pub fn on_text(&mut self, text: &str) -> Option<Hit> {
        if words(text).len() < MIN_TEXT_WORDS {
            return None;
        }
        let same = self.last_text.as_deref().is_some_and(|prev| similar_text(prev, text));
        self.text_streak = if same { self.text_streak + 1 } else { 1 };
        self.last_text = Some(text.to_string());
        (self.text_streak >= ALERT_AT).then(|| Hit { kind: LoopKind::Text, count: self.text_streak, what: short(text) })
    }

    /// Результат инструмента. Пустые подряд считаются только на не-Anthropic маршруте (`foreign`).
    pub fn on_tool_result(&mut self, name: &str, result: &str, foreign: bool) -> Option<Hit> {
        if !result.trim().is_empty() || !foreign {
            self.empty_streak = 0;
            return None;
        }
        self.empty_streak += 1;
        (self.empty_streak >= ALERT_AT).then(|| Hit { kind: LoopKind::Empty, count: self.empty_streak, what: format!("последний — {name}") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_command_tails_and_spaces() {
        assert_eq!(normalize_command("git  status\n --short || true"), "git status --short");
        assert_eq!(normalize_command("cargo test 2>&1 | tail -n 40"), "cargo test");
        assert_eq!(normalize_command("ls 2>/dev/null ; true"), "ls");
        assert_eq!(normalize_command("echo a || b"), "echo a || b");
    }

    #[test]
    fn jaccard_and_similarity() {
        let a = shingles("один два три четыре", 3);
        assert_eq!(a.len(), 2);
        assert!((jaccard(&a, &a) - 1.0).abs() < 1e-9);
        assert_eq!(jaccard(&a, &shingles("пять шесть семь", 3)), 0.0);
        let t = "Нативные Cursor-инструменты на шлюзе недоступны — переключаюсь на сессионные. Три регрессии зелёные, main влит.";
        assert!(similar_text(t, &format!("{t} ")));
        assert!(similar_text(t, &t.replace("Три", "три")));
        assert!(!similar_text(t, "Совсем другой ответ про сборку и тесты проекта, ничего общего."));
        let cmd = "Bash: pwd && git status --short && git log -3 --oneline && git diff --stat && godot --headless --path . --import";
        assert!(similar_call(cmd, &cmd.replace("-3", "-5")));
        assert!(!similar_call("Bash: cargo test", "Bash: cargo build"));
    }

    #[test]
    fn repeated_call_fires_at_three_and_edit_resets() {
        let mut g = LoopGuard::new();
        let bash = |c: &str| json!({ "command": c });
        assert!(g.on_tool_call("Bash", &bash("git status")).is_none());
        assert!(g.on_tool_call("Bash", &bash("git  status || true")).is_none());
        let hit = g.on_tool_call("Bash", &bash("git status 2>&1")).unwrap();
        assert_eq!((hit.kind, hit.count), (LoopKind::Tool, 3));
        // Цикл «правка → тест» — не петля.
        let mut g = LoopGuard::new();
        for _ in 0..5 {
            assert!(g.on_tool_call("Bash", &bash("cargo test")).is_none());
            assert!(g.on_tool_call("Edit", &json!({ "file_path": "a.rs" })).is_none());
        }
    }

    #[test]
    fn no_false_loops_in_normal_work() {
        let mut g = LoopGuard::new();
        // Список задач приходит целиком при каждой отметке — это не петля.
        let todos = |done: usize| {
            let items: Vec<Value> = (0..6)
                .map(|i| json!({ "content": format!("Шаг {i}: правка модуля"), "status": if i < done { "completed" } else { "pending" }, "activeForm": "Правлю" }))
                .collect();
            json!({ "todos": items })
        };
        for i in 0..8 {
            assert!(g.on_tool_call("TodoWrite", &todos(i)).is_none());
            assert!(g.on_tool_call("TaskOutput", &json!({ "task_id": "b1" })).is_none());
        }
        // Поиск с теми же опциями и разными шаблонами — разные вызовы.
        let grep = |p: &str| json!({ "pattern": p, "path": "src", "output_mode": "content", "-n": true, "-C": 3, "glob": "*.rs", "head_limit": 50 });
        for p in ["alpha", "beta", "gamma", "delta", "omega", "sigma"] {
            assert!(g.on_tool_call("Grep", &grep(p)).is_none(), "{p}");
        }
        // Правка через Bash, потом тот же тест — не петля.
        let bash = |c: &str| json!({ "command": c });
        for i in 0..6 {
            assert!(g.on_tool_call("Bash", &bash("cargo test --workspace 2>&1 | tail -n 40")).is_none());
            assert!(g.on_tool_call("Bash", &bash(&format!("sed -i 's/a{i}/b/' src/lib.rs"))).is_none());
        }
        // А тот же Grep три раза подряд — петля.
        let hit = (0..3).filter_map(|_| g.on_tool_call("Grep", &grep("alpha"))).last().unwrap();
        assert_eq!(hit.kind, LoopKind::Tool);
    }

    #[test]
    fn write_commands() {
        for c in ["sed -i 's/a/b/' f", "perl -pi -e 's/a/b/' f", "echo x > out.txt", "cat a >> b", "python3 gen.py | tee x", "git apply p.diff", "cp a b"] {
            assert!(writes_files(c), "{c}");
        }
        for c in ["cargo test 2>&1", "ls > /dev/null", "git status", "grep -n x f", "sed -n 1,5p f", "echo a 2>&1 | head"] {
            assert!(!writes_files(c), "{c}");
        }
    }

    #[test]
    fn repeated_text_streak() {
        let mut g = LoopGuard::new();
        let t = "Три регрессии зелёные, main влит. Дальше импорт и полный набор проверок.";
        assert!(g.on_text(t).is_none());
        assert!(g.on_text("done").is_none(), "короткий текст не рвёт серию");
        assert!(g.on_text(t).is_none());
        assert_eq!(g.on_text(t).unwrap().count, 3);
        assert!(g.on_text("Теперь совсем другое: читаю вывод импорта и вижу ошибку в сцене.").is_none());
    }

    #[test]
    fn empty_results_only_on_foreign_route() {
        let mut g = LoopGuard::new();
        for _ in 0..4 {
            assert!(g.on_tool_result("Bash", "", false).is_none());
        }
        assert!(g.on_tool_result("Bash", " ", true).is_none());
        assert!(g.on_tool_result("Bash", "", true).is_none());
        assert_eq!(g.on_tool_result("Bash", "\n", true).unwrap().kind, LoopKind::Empty);
        assert!(g.on_tool_result("Bash", "ok", true).is_none());
        assert!(g.on_tool_result("Bash", "", true).is_none());
    }

    #[test]
    fn board_write_tools_and_config() {
        assert!(is_board_write("mcp__slvs__send_to_task"));
        assert!(is_board_write("mcp__slvs__delete_task"));
        assert!(!is_board_write("mcp__agtx__send_to_task"));
        assert!(!is_board_write("send_to_task"));
        assert!(is_board_write("mcp__slvs__message_peer"));
        assert!(!is_board_write("mcp__slvs__list_tasks"));
        assert_eq!(LoopGuardConfig::from_config(&Value::Null).auto_interrupt_at, 5);
        assert_eq!(LoopGuardConfig::from_config(&json!({ "autoInterruptAt": 0 })).auto_interrupt_at, 0);
    }
}
