//! Разбор строки оболочки — один на все проверки: «разрешать всегда» ([`crate::rules`]), жёсткий
//! запрет ([`crate::hard_deny`]) и режим «в рамках проекта» ([`crate::autonomy`]).
//!
//! Разбор эвристический, поэтому команда читается двумя способами, и проверки берут худшее:
//! * простое прочтение — разделители `&&`, `||`, `;`, `|`, перевод строки вне кавычек, больше ничего
//!   (ни `\`, ни комментариев): так команду видела `rules`;
//! * прочтение оболочки — ещё одиночный `&`, `(`, `)`, `|&`, `;;`, экранирование `\`, комментарии `#`,
//!   слова без кавычек: так команду видел `hard_deny`.
//!
//! Где прочтения расходятся (`a \; rm x`, `ls # ; rm x`, `sleep 1 & rm x`), опасную часть видит хотя бы
//! одно из них. Тела here-doc и подстановки (`$(…)`, `` `…` ``, `<(…)`, `>(…)`) — [`strip_heredocs`]
//! и [`substitutions`].

use std::sync::OnceLock;

use regex::Regex;

/// Простая команда.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Segment {
    /// Текст части как в команде (с кавычками): «git -C "a b" status».
    pub raw: String,
    /// Слова без кавычек и `\`: `["git", "-C", "a b", "status"]`.
    pub words: Vec<String>,
    /// Вход — вывод предыдущей части (`a | b`).
    pub piped: bool,
}

/// Оба прочтения команды (одно, если они совпали). Внутри прочтения части идут по порядку: `cd`
/// в одной части действует на следующие.
pub(crate) fn readings(script: &str) -> Vec<Vec<Segment>> {
    let shell = shell_split(script);
    let plain = plain_split(script);
    if plain.iter().map(|s| &s.raw).eq(shell.iter().map(|s| &s.raw)) {
        vec![shell]
    } else {
        vec![plain, shell]
    }
}

/// Части команды из обоих прочтений, без повторов: сначала простого, потом оболочки.
pub(crate) fn segments(script: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for seg in plain_split(script).into_iter().chain(shell_split(script)) {
        if !out.contains(&seg.raw) {
            out.push(seg.raw);
        }
    }
    out
}

/// Слова части с кавычками как есть: `echo "a b" c` → `["echo", "\"a b\"", "c"]`.
pub(crate) fn words(segment: &str) -> Vec<String> {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    re(r#""[^"]*"|'[^']*'|\S+"#, &WORDS).find_iter(segment).map(|m| m.as_str().to_string()).collect()
}

fn re(pattern: &'static str, cell: &'static OnceLock<Regex>) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("regex"))
}

/// Простое прочтение: `&&`, `||`, `;`, `|`, перевод строки вне кавычек.
fn plain_split(command: &str) -> Vec<Segment> {
    let chars: Vec<char> = command.chars().collect();
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut piped = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            cur.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            cur.push(ch);
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        if (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
            parts.push((std::mem::take(&mut cur), piped));
            piped = false;
            i += 2;
            continue;
        }
        if ch == ';' || ch == '|' || ch == '\n' {
            parts.push((std::mem::take(&mut cur), piped));
            piped = ch == '|';
            i += 1;
            continue;
        }
        cur.push(ch);
        i += 1;
    }
    parts.push((cur, piped));
    parts
        .into_iter()
        .map(|(p, piped)| (p.trim().to_string(), piped))
        .filter(|(p, _)| !p.is_empty())
        .map(|(raw, piped)| {
            let words = shell_split(&raw).into_iter().flat_map(|s| s.words).collect();
            Segment { raw, words, piped }
        })
        .collect()
}

/// Прочтение оболочки: кавычки и `\` снимаются, разделители `;`, `&`, `|`, `&&`, `||`, `|&`, `;;`,
/// перевод строки, `(`, `)`; `#` в начале слова — комментарий.
fn shell_split(script: &str) -> Vec<Segment> {
    let chars: Vec<char> = script.chars().collect();
    let mut segs = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut piped = false;
    // Начало и конец текста текущей части (индексы символов).
    let mut span: Option<(usize, usize)> = None;
    let mut i = 0;
    let end_word = |words: &mut Vec<String>, cur: &mut String, has: &mut bool| {
        if *has {
            words.push(std::mem::take(cur));
            *has = false;
        }
    };
    let raw_of = |span: Option<(usize, usize)>| span.map(|(s, e)| chars[s..e.min(chars.len())].iter().collect::<String>().trim().to_string()).unwrap_or_default();
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        let mut word = true;
        match c {
            '\'' => {
                has = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    cur.push(chars[i]);
                    i += 1;
                }
            }
            '"' => {
                has = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() && matches!(chars[i + 1], '"' | '\\' | '$' | '`') {
                        i += 1;
                    }
                    cur.push(chars[i]);
                    i += 1;
                }
            }
            '\\' => {
                if i + 1 < chars.len() {
                    if chars[i + 1] != '\n' {
                        cur.push(chars[i + 1]);
                        has = true;
                    }
                    i += 1;
                }
            }
            '#' if !has => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            ' ' | '\t' => {
                end_word(&mut words, &mut cur, &mut has);
                word = false;
            }
            // `2>&1`, `&>file`, `>&2` — часть перенаправления, не разделитель.
            '&' if (has && (cur.ends_with('>') || cur.ends_with('<'))) || chars.get(i + 1) == Some(&'>') => {
                cur.push(c);
                has = true;
            }
            ';' | '&' | '|' | '\n' | '(' | ')' => {
                end_word(&mut words, &mut cur, &mut has);
                word = false;
                let next = chars.get(i + 1).copied();
                let pipe = c == '|' && next != Some('|');
                if (c == '&' && next == Some('&')) || (c == '|' && matches!(next, Some('|') | Some('&'))) || (c == ';' && next == Some(';')) {
                    i += 1;
                }
                if !words.is_empty() {
                    segs.push(Segment { raw: raw_of(span), words: std::mem::take(&mut words), piped });
                }
                span = None;
                piped = pipe;
            }
            _ => {
                cur.push(c);
                has = true;
            }
        }
        i += 1;
        if word {
            span = Some((span.map_or(start, |s| s.0), i));
        }
    }
    end_word(&mut words, &mut cur, &mut has);
    if !words.is_empty() {
        segs.push(Segment { raw: raw_of(span), words, piped });
    }
    segs
}

/// Команды в `$(…)`, `` `…` ``, `<(…)`, `>(…)` (вне одинарных кавычек, без вложенных скобок).
pub(crate) fn substitutions(command: &str) -> Vec<String> {
    static SINGLE: OnceLock<Regex> = OnceLock::new();
    let bare = re(r"'[^']*'", &SINGLE).replace_all(command, "''");
    substitutions_in(&bare)
}

/// То же без учёта кавычек: в теле here-doc одинарные кавычки — обычный текст.
fn substitutions_in(text: &str) -> Vec<String> {
    static SUB: OnceLock<Regex> = OnceLock::new();
    re(r"[$<>]\(([^()]*)\)|`([^`]*)`", &SUB).captures_iter(text).filter_map(|c| c.get(1).or(c.get(2)).map(|m| m.as_str().to_string())).collect()
}

/// Есть ли подстановка команды (вне одинарных кавычек).
pub(crate) fn has_substitution(command: &str) -> bool {
    static SINGLE: OnceLock<Regex> = OnceLock::new();
    static SUB: OnceLock<Regex> = OnceLock::new();
    let bare = re(r"'[^']*'", &SINGLE).replace_all(command, "''");
    re(r"[$<>]\(|`", &SUB).is_match(&bare)
}

/// Команда без тел here-doc.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Stripped {
    /// Команда: тела-текст убраны вместе со строкой-концом, тела в оболочку (`bash <<EOF`) оставлены.
    pub script: String,
    /// Подстановки из убранных тел с концом без кавычек (`cat <<EOF` … `$(…)` …): оболочка их выполняет.
    pub expanded: Vec<String>,
    /// В команде есть here-doc.
    pub heredoc: bool,
    /// Тело here-doc идёт в оболочку (`bash <<'EOF'`): у неё свои переменные, подставлять известные
    /// значения в текст нельзя.
    pub to_shell: bool,
}

/// Тела here-doc — текст (`cat > notes.md <<EOF`), кроме тех, что идут в оболочку (`bash <<EOF`,
/// `cat <<EOF | sh`). Тело без строки-конца не убирается: оно читается как команды.
pub(crate) fn strip_heredocs(command: &str) -> Stripped {
    static SHELL: OnceLock<Regex> = OnceLock::new();
    let shell = re(r"(?:^|[\s;&|(])(?:\S*/)?(?:ba|z|da|k|mk|fi)?sh(?:\s|$)", &SHELL);
    let lines: Vec<&str> = command.lines().collect();
    let mut out = Stripped::default();
    let mut kept: Vec<&str> = Vec::new();
    let mut ctx: Vec<char> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        kept.push(line);
        let marks = heredoc_marks(line, &mut ctx);
        out.heredoc |= !marks.is_empty();
        let to_shell = shell.is_match(line);
        out.to_shell |= to_shell && !marks.is_empty();
        let mut next = i + 1;
        for (end, quoted) in marks {
            // `<<-` снимает табуляции перед концом: сравниваем без пробелов по краям.
            let Some(stop) = (next..lines.len()).find(|&j| lines[j].trim() == end) else { break };
            let body = &lines[next..stop];
            if to_shell {
                kept.extend_from_slice(body);
            } else if !quoted {
                out.expanded.extend(body.iter().flat_map(|l| substitutions_in(l)));
            }
            next = stop + 1;
        }
        i = next;
    }
    out.script = kept.join("\n");
    out
}

/// Начала here-doc в строке: (конец, конец в кавычках). `ctx` — открытые кавычки и `$(` с прошлых
/// строк: `<<` в кавычках и в комментарии — не here-doc, `<<<` — here-string.
fn heredoc_marks(line: &str, ctx: &mut Vec<char>) -> Vec<(String, bool)> {
    let c: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut word_start = true;
    let mut k = 0;
    while k < c.len() {
        let ch = c[k];
        match ctx.last() {
            Some('\'') => {
                if ch == '\'' {
                    ctx.pop();
                }
                k += 1;
                continue;
            }
            Some('"') => {
                match ch {
                    '\\' => k += 1,
                    '"' => {
                        ctx.pop();
                    }
                    '$' if c.get(k + 1) == Some(&'(') => {
                        ctx.push('(');
                        k += 1;
                    }
                    '`' => ctx.push('`'),
                    _ => {}
                }
                k += 1;
                continue;
            }
            _ => {}
        }
        match ch {
            '\\' => k += 1,
            '\'' | '"' => ctx.push(ch),
            '(' => ctx.push('('),
            ')' if ctx.last() == Some(&'(') => {
                ctx.pop();
            }
            '`' if ctx.last() == Some(&'`') => {
                ctx.pop();
            }
            '`' => ctx.push('`'),
            '#' if word_start => break,
            '<' if c.get(k + 1) == Some(&'<') && c.get(k + 2) != Some(&'<') && (k == 0 || c[k - 1] != '<') => {
                let mut j = k + 2;
                if c.get(j) == Some(&'-') {
                    j += 1;
                }
                while c.get(j).is_some_and(|x| *x == ' ' || *x == '\t') {
                    j += 1;
                }
                if c.get(j).is_some_and(|x| x.is_ascii_alphabetic() || matches!(x, '_' | '\'' | '"' | '\\')) {
                    let (end, quoted, after) = delimiter(&c, j);
                    if !end.is_empty() {
                        out.push((end, quoted));
                    }
                    k = after;
                    word_start = false;
                    continue;
                }
                k += 1;
            }
            _ => {}
        }
        word_start = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')');
        k += 1;
    }
    out
}

/// Слово-конец here-doc с позиции `j`: (конец без кавычек, были ли кавычки или `\`, позиция после).
fn delimiter(c: &[char], mut j: usize) -> (String, bool, usize) {
    let mut end = String::new();
    let mut quoted = false;
    while j < c.len() && !c[j].is_whitespace() && !matches!(c[j], ';' | '&' | '|' | '(' | ')' | '<' | '>') {
        match c[j] {
            q @ ('\'' | '"') => {
                quoted = true;
                j += 1;
                while j < c.len() && c[j] != q {
                    end.push(c[j]);
                    j += 1;
                }
            }
            '\\' => {
                quoted = true;
                if let Some(x) = c.get(j + 1) {
                    end.push(*x);
                }
                j += 1;
            }
            x => end.push(x),
        }
        j += 1;
    }
    (end, quoted, j.min(c.len()))
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
