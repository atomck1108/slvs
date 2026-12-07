//! Подсказка на лету: расточительный образец в последних ответах сессии.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::claude_api::OutgoingMessage;
use crate::Desk;

use super::super::memory::Agent;
use super::parse::{parse, short};
use super::waste::{can_batch, learn_parallel, single_read_runs};
use super::Response;

/// Ключ записи проекта (`true`/`false`); действует на лету.
pub const LIVE_KEY: &str = "efficiencyNudges";

/// Подсказки: одиночных чтений подряд, одинаковых вызовов, простых команд shell подряд.
pub const NUDGE_SERIAL: usize = 5;
pub const NUDGE_REPEAT: usize = 3;
pub const NUDGE_BASH: usize = 4;
/// Не чаще одной подсказки на столько ходов сессии.
pub const NUDGE_EVERY_TURNS: usize = 5;
/// Подсказка смотрит на столько последних байт транскрипта.
const NUDGE_TAIL_BYTES: u64 = 2 * 1024 * 1024;

// ---------- подсказка на лету ----------

/// Расточительный образец в последних ответах.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    /// Столько ответов подряд по одному чтению.
    Serial(usize),
    /// Вызов повторён столько раз без правок.
    Repeat(usize, String),
    /// Столько простых команд shell подряд.
    BashChain(usize),
}

impl Pattern {
    pub fn hint(&self) -> String {
        let body = match self {
            Pattern::Serial(n) => format!("{n} ответов подряд по одному чтению — независимые вызовы отправляй вместе в одном ответе."),
            Pattern::Repeat(n, what) => format!("«{what}» вызван {n} раза без правок между ними — результат уже в контексте, не повторяй."),
            Pattern::BashChain(n) => format!("{n} простых команд shell подряд — объединяй их в одну через && или ; с фильтрами head/grep."),
        };
        format!("[панель] Экономия вызовов: {body}")
    }
}

/// Самый явный образец (повтор → цепочка shell → по одному) или `None`.
pub fn detect(rs: &[Response]) -> Option<Pattern> {
    learn_parallel(rs);
    // Повторы: тот же ключ без правок между ними.
    let mut counts: HashMap<u64, (usize, String, bool)> = HashMap::new();
    let mut worst: Option<(usize, String)> = None;
    for r in rs {
        if r.turn_start || r.after_compact {
            counts.clear();
        }
        for c in &r.calls {
            let counts_it = (c.read_only || c.name == "Bash") && !c.poll;
            if c.edit || c.runs {
                let keep = counts.remove(&c.key);
                if c.edit {
                    counts.clear();
                } else {
                    counts.retain(|_, v| !v.2);
                }
                if let Some(k) = keep {
                    counts.insert(c.key, k);
                }
            }
            if counts_it {
                let e = counts.entry(c.key).or_insert((0, c.label.clone(), c.name == "Bash"));
                e.0 += 1;
                if e.0 >= NUDGE_REPEAT && worst.as_ref().is_none_or(|w| e.0 > w.0) {
                    worst = Some((e.0, short(&e.1, 80)));
                }
            }
        }
    }
    if let Some((n, what)) = worst {
        return Some(Pattern::Repeat(n, what));
    }
    let runs = single_read_runs(rs);
    let mut bash = 0;
    for &(a, b) in &runs {
        let mut cur = 0;
        for r in &rs[a..b] {
            cur = if r.calls[0].trivial_bash { cur + 1 } else { 0 };
            bash = bash.max(cur);
        }
    }
    if bash >= NUDGE_BASH {
        return Some(Pattern::BashChain(bash));
    }
    let serial = runs.iter().filter(|(a, _)| can_batch(&rs[*a].model)).map(|(a, b)| b - a).max().unwrap_or(0);
    (serial >= NUDGE_SERIAL).then_some(Pattern::Serial(serial))
}

/// Подсказки включены у проекта (по умолчанию — да).
pub fn enabled(desk: &Desk, pid: &str) -> bool {
    super::super::tuning::entry(desk, pid).and_then(|e| e[LIVE_KEY].as_bool()).unwrap_or(true)
}

/// Последняя подсказка сессии: id последнего ответа, который она видела.
fn nudged() -> &'static Mutex<HashMap<String, String>> {
    static M: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Хвост транскрипта (последние `max` байт, с целой строки).
fn read_tail(path: &Path, max: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(max);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    Some(if from > 0 { text.split_once('\n').map(|x| x.1.to_string()).unwrap_or_default() } else { text })
}

/// Решение о подсказке по ответам сессии и id ответа прошлой подсказки: сама подсказка и id
/// последнего ответа. Новых ходов после прошлой меньше [`NUDGE_EVERY_TURNS`] — молчим.
pub fn decide(rs: &[Response], last: Option<&str>) -> Option<(Pattern, String)> {
    let from = match last.and_then(|id| rs.iter().position(|r| r.msg_id == id)) {
        Some(p) => {
            let turns = rs[p + 1..].iter().filter(|r| r.turn_start).count();
            if turns < NUDGE_EVERY_TURNS {
                return None;
            }
            p + 1
        }
        None => 0,
    };
    let p = detect(&rs[from..])?;
    Some((p, rs.last()?.msg_id.clone()))
}

/// Сессия CLI и папка агента: (sdk id, cwd).
fn session_of(desk: &Desk, pid: &str, agent: &Agent) -> Option<(String, Option<String>)> {
    match agent {
        Agent::Task(id) => {
            let t = desk.board.task(pid, id).ok()?;
            Some((t.sdk_session_id?, t.worktree))
        }
        Agent::Curator => {
            let sdk = desk.board.get(pid).curator.sdk_session_id.clone()?;
            let cwd = desk.claude().find_stored_session(&sdk).and_then(|s| s.cwd);
            Some((sdk, cwd))
        }
        // Обычный чат: подсказок об экономии вызовов нет (как до плана чата).
        Agent::Chat(_) => None,
    }
}

/// Дописать к сообщению панели подсказку об экономии вызовов, если сессия расточительна.
pub fn nudge(desk: &Desk, pid: &str, agent: &Agent, mut msg: OutgoingMessage) -> OutgoingMessage {
    if !enabled(desk, pid) {
        return msg;
    }
    let Some((sdk, cwd)) = session_of(desk, pid, agent) else { return msg };
    let Some(path) = desk_claude::history::find_transcript(&desk_claude::history::claude_config_dir(), &sdk, cwd.as_deref()) else { return msg };
    let Some(text) = read_tail(&path, NUDGE_TAIL_BYTES) else { return msg };
    let rs = parse(&text);
    let last = nudged().lock().unwrap().get(&sdk).cloned();
    let Some((p, seen)) = decide(&rs, last.as_deref()) else { return msg };
    nudged().lock().unwrap().insert(sdk, seen);
    let hint = p.hint();
    msg.prompt = format!("{}\n\n{hint}", msg.prompt.trim_end());
    match agent {
        Agent::Task(id) => desk.board.log(pid, id, "efficiency", &hint),
        Agent::Curator => tracing::info!("доска {pid}: подсказка куратору: {hint}"),
        Agent::Chat(_) => {}
    }
    msg
}
