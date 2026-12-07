//! Выжимка прежнего разговора для передачи дел: ходы из ленты (транскрипт CLI), урезанные по бюджету.
//!
//! Ход — просьба владельца (сообщение в чат) и всё, что модель сделала в ответ: текст и команды.
//! В выжимку всегда попадают первая просьба разговора и последний ход (в том числе оборванный),
//! дальше — сколько влезет ходов с конца. Рассуждения, ход субагентов и сырые результаты
//! инструментов не копируются: от команды Bash — код выхода и короткий хвост вывода, остальные
//! инструменты — счётчиком. Картинки и вложения — только именем. Опущенное дочитывается
//! инструментом `read_history` (номера ходов те же, что здесь).

use crate::types::{ChatItem, ToolStatus};

/// Бюджет выжимки по умолчанию (токены, `board.context.handoffTokens`).
pub const DEFAULT_TOKENS: u64 = 16_000;

/// Оценка токенов текста: ≈ 4 байта на токен (как у `oversize::TranscriptSize`).
pub fn tokens(s: &str) -> u64 {
    (s.len() as u64).div_ceil(4)
}

/// Команда хода: Bash — `$ команда → код`, хвост вывода; субагент — описание и исход.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cmd {
    pub line: String,
    pub tail: String,
}

/// Один ход прежнего разговора.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turn {
    /// Номер с 1 — тот же в выжимке и в `read_history`.
    pub n: usize,
    pub ts: String,
    /// Просьба владельца (без служебных блоков панели); пусто — ход начат не владельцем.
    pub ask: String,
    /// Вложения: имена файлов (без содержимого).
    pub files: Vec<String>,
    /// Текст ответов модели по порядку.
    pub reply: Vec<String>,
    pub cmds: Vec<Cmd>,
    /// Прочие инструменты: имя → сколько раз.
    pub other: Vec<(String, usize)>,
    /// Ход оборвался: ответа после последнего действия нет, ошибка хода, вызов не завершён.
    pub interrupted: bool,
}

impl Turn {
    fn count(&mut self, name: &str) {
        match self.other.iter_mut().find(|(n, _)| n == name) {
            Some((_, c)) => *c += 1,
            None => self.other.push((name.to_string(), 1)),
        }
    }

    /// Текст хода для поиска (`read_history query`).
    pub fn haystack(&self) -> String {
        let mut s = self.ask.clone();
        for r in &self.reply {
            s.push('\n');
            s.push_str(r);
        }
        for c in &self.cmds {
            s.push('\n');
            s.push_str(&c.line);
            s.push('\n');
            s.push_str(&c.tail);
        }
        s
    }
}

/// Код выхода Bash по статусу и тексту результата (`Exit code 2` в начале ошибки CLI).
fn exit_of(status: ToolStatus, result: Option<&str>) -> String {
    match status {
        ToolStatus::Ok => "код 0".into(),
        ToolStatus::Running => "не завершена".into(),
        ToolStatus::Denied => "отклонена".into(),
        ToolStatus::Error => {
            let code = result.and_then(|r| {
                let i = r.find("Exit code ")?;
                let d: String = r[i + 10..].chars().take_while(|c| c.is_ascii_digit()).collect();
                (!d.is_empty()).then_some(d)
            });
            code.map(|c| format!("код {c}")).unwrap_or_else(|| "ошибка".into())
        }
    }
}

/// Последние строки вывода (≤ 3 строк, ≤ 300 байт).
fn tail_of(result: Option<&str>) -> String {
    let Some(r) = result else { return String::new() };
    let lines: Vec<&str> = r.lines().map(str::trim_end).filter(|l| !l.trim().is_empty() && !l.starts_with("Exit code ")).collect();
    let from = lines.len().saturating_sub(3);
    let t = lines[from..].iter().map(|l| clip(l, 160)).collect::<Vec<_>>().join("\n");
    clip_tail(&t, 300)
}

/// Ходы из ленты: каждое сообщение владельца начинает новый ход.
pub fn turns(items: &[ChatItem]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    // Ответ после последнего действия: был ли текст модели после последнего вызова инструмента.
    let mut answered = Vec::<bool>::new();
    let cur = |out: &mut Vec<Turn>, answered: &mut Vec<bool>, ts: &str| {
        if out.is_empty() {
            out.push(Turn { n: 1, ts: ts.to_string(), ..Default::default() });
            answered.push(false);
        }
    };
    for item in items {
        match item {
            ChatItem::User { ts, text, attachments, .. } => {
                let text = crate::injected::strip(text).trim().to_string();
                let files: Vec<String> = attachments.iter().flatten().map(|a| a.name.clone()).collect();
                if text.is_empty() && files.is_empty() {
                    continue;
                }
                out.push(Turn { n: out.len() + 1, ts: ts.clone(), ask: text, files, ..Default::default() });
                answered.push(false);
            }
            ChatItem::Assistant { ts, text, streaming, parent_id: None, .. } => {
                cur(&mut out, &mut answered, ts);
                let t = out.last_mut().unwrap();
                if !text.trim().is_empty() {
                    t.reply.push(text.trim().to_string());
                    *answered.last_mut().unwrap() = !streaming;
                }
                if *streaming {
                    t.interrupted = true;
                }
            }
            ChatItem::Tool { ts, name, input, status, result, parent_id: None, .. } => {
                cur(&mut out, &mut answered, ts);
                let t = out.last_mut().unwrap();
                *answered.last_mut().unwrap() = false;
                if *status == ToolStatus::Running {
                    t.interrupted = true;
                }
                let s = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if name == "Bash" {
                    let cmd = s("command");
                    let first = cmd.lines().next().unwrap_or("");
                    let more = if cmd.lines().count() > 1 { " …" } else { "" };
                    t.cmds.push(Cmd { line: format!("`{}{more}` → {}", clip(first, 200), exit_of(*status, result.as_deref())), tail: tail_of(result.as_deref()) });
                } else if crate::transcript::is_subagent_tool(name) {
                    let what = if s("description").is_empty() { s("prompt") } else { s("description") };
                    let how = match status {
                        ToolStatus::Ok => "готово",
                        ToolStatus::Error => "ошибка",
                        ToolStatus::Denied => "отклонён",
                        ToolStatus::Running => "не завершён",
                    };
                    t.cmds.push(Cmd { line: format!("субагент «{}» → {how}", clip(&what, 120)), tail: String::new() });
                } else {
                    t.count(name);
                }
            }
            ChatItem::Result { is_error, text, .. } => {
                if let Some(t) = out.last_mut() {
                    if *is_error {
                        t.interrupted = true;
                        if let Some(x) = text.as_deref().filter(|x| !x.trim().is_empty()) {
                            t.reply.push(format!("[ход оборвался: {}]", clip(x.trim(), 200)));
                        }
                    } else {
                        *answered.last_mut().unwrap() = true;
                    }
                }
            }
            _ => {}
        }
    }
    // Последний ход без ответа после последнего действия — оборвался.
    if let (Some(t), Some(a)) = (out.last_mut(), answered.last()) {
        if !a {
            t.interrupted = true;
        }
    }
    out
}

/// Первые `n` байт (по границе символа) с «…».
pub fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.len() <= n {
        return s.to_string();
    }
    let mut end = n.saturating_sub(3);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Последние `n` байт с «…» в начале.
fn clip_tail(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut start = s.len() - n.saturating_sub(3);
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &s[start..])
}

/// Начало и конец длинного текста (итог ответа обычно в конце).
fn clip_mid(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.len() <= n {
        return s.to_string();
    }
    let head = clip(s, n * 3 / 5);
    let tail = clip_tail(s, n.saturating_sub(head.len() + 8));
    format!("{} […] {}", head.trim_end_matches('…'), tail.trim_start_matches('…'))
}

/// Пределы текста хода (байт).
#[derive(Debug, Clone, Copy)]
struct Limits {
    ask: usize,
    reply: usize,
    cmds: usize,
}

const NORMAL: Limits = Limits { ask: 3000, reply: 4000, cmds: 8 };
/// `read_history`: подробнее.
const FULL: Limits = Limits { ask: 12_000, reply: 12_000, cmds: 30 };

fn render(t: &Turn, l: Limits, ask_only: bool) -> String {
    let time = t.ts.get(11..16).map(|h| format!(" · {h}")).unwrap_or_default();
    let mark = if t.interrupted { " — оборвался" } else { "" };
    let mut s = format!("### Ход {}{time}{mark}\n", t.n);
    if !t.ask.is_empty() {
        s.push_str(&format!("Владелец: {}\n", clip_mid(&t.ask, l.ask)));
    }
    if !t.files.is_empty() {
        s.push_str(&format!("[вложения, содержимое не копируется: {}]\n", t.files.join(", ")));
    }
    if ask_only {
        return s;
    }
    if !t.reply.is_empty() {
        s.push_str(&format!("Ты: {}\n", clip_mid(&t.reply.join("\n\n"), l.reply)));
    }
    if !t.cmds.is_empty() {
        let skip = t.cmds.len().saturating_sub(l.cmds);
        if skip > 0 {
            s.push_str(&format!("Команды (последние {} из {}):\n", l.cmds, t.cmds.len()));
        } else {
            s.push_str("Команды:\n");
        }
        for c in &t.cmds[skip..] {
            s.push_str(&format!("- {}\n", c.line));
            for line in c.tail.lines() {
                s.push_str(&format!("    {line}\n"));
            }
        }
    }
    if !t.other.is_empty() {
        s.push_str(&format!("Инструменты: {}\n", t.other.iter().map(|(n, c)| if *c > 1 { format!("{n}×{c}") } else { n.clone() }).collect::<Vec<_>>().join(", ")));
    }
    s
}

/// Текст хода целиком (для `read_history`).
pub fn render_full(t: &Turn) -> String {
    render(t, FULL, false)
}

/// Ход не длиннее `max` байт: сначала обычный вид, потом урезанный.
fn render_within(t: &Turn, max: usize, ask_only: bool) -> String {
    let r = render(t, NORMAL, ask_only);
    if r.len() <= max {
        return r;
    }
    let mut l = Limits { ask: (max / 3).max(200), reply: (max / 2).max(200), cmds: 4 };
    for _ in 0..6 {
        let r = render(t, l, ask_only);
        if r.len() <= max {
            return r;
        }
        l = Limits { ask: l.ask * 2 / 3, reply: l.reply / 2, cmds: l.cmds.saturating_sub(1) };
    }
    clip(&render(t, l, ask_only), max)
}

/// Выжимка: заголовок, первая просьба, строка об опущенном, последние ходы. Пусто — ходов нет.
/// `hint` — как дочитать опущенное (`read_history`); `None` — прежняя часть только в старых чатах.
pub fn digest(turns: &[Turn], budget_tokens: u64, hint: Option<&str>) -> Option<String> {
    let n = turns.len();
    if n == 0 || budget_tokens == 0 {
        return None;
    }
    let budget = (budget_tokens as usize).saturating_mul(4);
    let head = format!("Ходов в прежнем разговоре: {n}.");
    let full: Vec<String> = turns.iter().map(|t| render(t, NORMAL, false)).collect();
    let total: usize = full.iter().map(String::len).sum::<usize>() + head.len() + 2;
    if total <= budget {
        return Some(format!("{head}\n\n{}", full.join("\n")).trim_end().to_string());
    }
    // Место под строку об опущенном (~300 байт) и заголовок.
    let reserve = head.len() + 400 + hint.map_or(0, str::len);
    let room = budget.saturating_sub(reserve);
    let last = render_within(&turns[n - 1], room / 2, false);
    let first = if n > 1 { render_within(&turns[0], (room / 4).min(room.saturating_sub(last.len())), true) } else { String::new() };
    let mut used = last.len() + first.len();
    let mut tail = vec![last];
    let mut k = n - 1; // индекс (с 0) первого хода, вошедшего с конца
    while k > 1 {
        let r = &full[k - 1];
        if used + r.len() + 1 > room {
            break;
        }
        used += r.len() + 1;
        tail.push(r.clone());
        k -= 1;
    }
    tail.reverse();
    let mut out = vec![head];
    if n > 1 {
        out.push(format!("Первая просьба разговора:\n{}", first.trim_end()));
    }
    // Опущены ходы с номерами 2..=k (с конца вошёл ход k+1); у первого опущен ответ.
    let mut omitted = match k {
        0 | 1 => String::new(),
        2 => "… опущен ход 2".to_string(),
        _ => format!("… опущено ходов: {} (с 2 по {k})", k - 1),
    };
    if n > 1 {
        if !omitted.is_empty() {
            omitted.push_str("; ");
        } else {
            omitted.push_str("… ");
        }
        omitted.push_str("ответ на первую просьбу опущен");
    }
    if !omitted.is_empty() {
        omitted.push_str(&match hint {
            Some(h) => format!(". Прочитать: {h}"),
            None => ". Прежняя часть сохранена и открывается в старых чатах".into(),
        });
        out.push(omitted);
    }
    out.push(tail.join("\n").trim_end().to_string());
    Some(out.join("\n\n"))
}

/// Ответ `read_history`: ходы по номерам или поиску, не больше `max` байт.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub total: usize,
    pub turns: Vec<(usize, String)>,
    /// Не всё влезло: следующий номер для `from`.
    pub next_from: Option<usize>,
    pub truncated: bool,
}

/// Ходы `from..=to` (с 1) или содержащие `query` (без учёта регистра), подряд, пока влезают в `max` байт.
pub fn read(turns: &[Turn], from: Option<usize>, to: Option<usize>, query: Option<&str>, max: usize) -> Read {
    let total = turns.len();
    let q = query.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());
    let from = from.unwrap_or(1).max(1);
    let to = to.unwrap_or(total).min(total);
    let picked: Vec<&Turn> = turns.iter().filter(|t| t.n >= from && t.n <= to).filter(|t| q.as_ref().is_none_or(|q| t.haystack().to_lowercase().contains(q.as_str()))).collect();
    let mut out = Read { total, turns: vec![], next_from: None, truncated: false };
    let mut used = 0usize;
    for t in picked {
        let r = render_full(t);
        let left = max.saturating_sub(used);
        if r.len() > left {
            // Первый ход длиннее предела — урезанным, иначе продолжение со следующего вызова.
            if out.turns.is_empty() && left > 200 {
                out.turns.push((t.n, clip(&r, left)));
                out.truncated = true;
                out.next_from = (t.n < to).then_some(t.n + 1);
            } else {
                out.truncated = true;
                out.next_from = Some(t.n);
            }
            break;
        }
        used += r.len();
        out.turns.push((t.n, r));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ChatAttachment;
    use serde_json::json;

    fn user(i: usize, text: &str) -> ChatItem {
        ChatItem::User { id: format!("u{i}"), ts: format!("2026-12-02T10:{:02}:00Z", i % 60), text: text.into(), with_context: false, attachments: None, queued: None }
    }
    fn asst(i: usize, text: &str) -> ChatItem {
        ChatItem::Assistant { id: format!("a{i}"), ts: "2026-12-02T10:00:00Z".into(), text: text.into(), streaming: false, parent_id: None }
    }
    fn bash(i: usize, cmd: &str, status: ToolStatus, result: &str) -> ChatItem {
        ChatItem::Tool {
            id: format!("t{i}"),
            ts: "2026-12-02T10:00:00Z".into(),
            name: "Bash".into(),
            input: json!({ "command": cmd }),
            status,
            result: Some(result.into()),
            parent_id: None,
            end_ts: None,
            subagent: None,
        }
    }

    fn convo(n: usize) -> Vec<ChatItem> {
        let mut v = vec![user(0, "ПЕРВАЯ ПРОСЬБА: почини доску")];
        v.push(asst(0, "Смотрю доску"));
        for i in 1..n {
            v.push(user(i, &format!("просьба {i} {}", "x".repeat(800))));
            v.push(bash(i, "cargo test", ToolStatus::Ok, "running 3 tests\ntest result: ok. 3 passed"));
            v.push(asst(i, &format!("ответ {i} {}", "y".repeat(1500))));
        }
        v
    }

    #[test]
    fn turns_split_by_owner_and_keep_commands() {
        let mut items = vec![
            user(0, "[S.L.V.S. — передача дел]\nстарое\n[/передача дел]\n\nсобери проект"),
            ChatItem::Thinking { id: "th".into(), ts: "t".into(), text: "думаю".into() },
            bash(1, "cargo build", ToolStatus::Error, "Exit code 101\nerror[E0425]: cannot find value\nerror: could not compile"),
            asst(1, "Сборка упала"),
            user(2, "посмотри скрин"),
        ];
        if let ChatItem::User { attachments, .. } = &mut items[4] {
            *attachments = Some(vec![ChatAttachment { name: "shot.png".into(), image: true, url: "/data/uploads/p/shot.png".into(), note: None }]);
        }
        let t = turns(&items);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].ask, "собери проект");
        assert_eq!(t[0].cmds[0].line, "`cargo build` → код 101");
        assert!(t[0].cmds[0].tail.ends_with("could not compile"));
        assert!(!t[0].interrupted);
        assert!(t[1].interrupted, "без ответа — оборвался");
        let d = digest(&t, 16_000, None).unwrap();
        assert!(d.contains("shot.png") && !d.contains("/data/uploads") && !d.contains("думаю") && !d.contains("старое"));
        assert!(d.contains("Ход 2") && d.contains("оборвался"));
    }

    #[test]
    fn digest_keeps_first_and_last_within_budget_in_order() {
        let mut items = convo(60);
        // Последний ход оборвался посреди команды.
        items.push(user(99, "ПОСЛЕДНЯЯ ПРОСЬБА: прогони clippy"));
        items.push(bash(99, "cargo clippy", ToolStatus::Running, ""));
        let t = turns(&items);
        assert_eq!(t.len(), 61);
        for budget in [16_000u64, 4000, 1500] {
            let d = digest(&t, budget, Some("read_history(from, to) или read_history(query)")).unwrap();
            assert!(tokens(&d) <= budget, "{} > {budget}", tokens(&d));
            let first = d.find("ПЕРВАЯ ПРОСЬБА").expect("первая просьба");
            let omitted = d.find("опущено ходов").expect("строка об опущенном");
            let last = d.find("ПОСЛЕДНЯЯ ПРОСЬБА").expect("последний ход");
            assert!(first < omitted && omitted < last);
            assert!(d.contains("Ход 61") && d.contains("оборвался") && d.contains("read_history"));
            // Ходы с конца — по порядку и без дыр.
            let nums: Vec<usize> = d.match_indices("### Ход ").map(|(i, _)| d[i + 11..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()).collect();
            assert_eq!(nums[0], 1);
            assert!(nums[1..].windows(2).all(|w| w[1] == w[0] + 1), "{nums:?}");
            assert_eq!(*nums.last().unwrap(), 61);
            // Строка об опущенном — ровно ходы между первым и вошедшими с конца.
            let tail_from = nums[1];
            assert!(d.contains(&format!("опущено ходов: {} (с 2 по {})", tail_from - 2, tail_from - 1)), "{tail_from}: {d}");
        }
        // Маленький разговор — целиком, без строки об опущенном.
        let small = turns(&convo(3));
        let d = digest(&small, 16_000, None).unwrap();
        assert!(!d.contains("опущено") && d.contains("ответ 2"));
        assert_eq!(digest(&[], 16_000, None), None);
    }

    #[test]
    fn huge_last_turn_is_clipped_not_dropped() {
        let items = vec![user(0, "начало"), asst(0, "ок"), user(1, &format!("КОНЕЦ {}", "z".repeat(200_000)))];
        let d = digest(&turns(&items), 2000, None).unwrap();
        assert!(tokens(&d) <= 2000 && d.contains("КОНЕЦ") && d.contains("начало"));
    }

    #[test]
    fn read_by_range_and_query_with_limit() {
        let t = turns(&convo(30));
        let r = read(&t, Some(5), Some(7), None, 100_000);
        assert_eq!(r.turns.iter().map(|x| x.0).collect::<Vec<_>>(), vec![5, 6, 7]);
        assert!(!r.truncated && r.total == 30);
        let r = read(&t, None, None, Some("ПРОСЬБА 12 "), 100_000);
        assert_eq!(r.turns.iter().map(|x| x.0).collect::<Vec<_>>(), vec![13]);
        let r = read(&t, Some(2), None, None, 6000);
        assert!(r.truncated && r.next_from.is_some());
        assert!(r.turns.iter().map(|x| x.1.len()).sum::<usize>() <= 6000);
        let r = read(&t, Some(2), None, None, 300);
        assert!(r.turns[0].1.len() <= 300 && r.truncated);
    }
}
