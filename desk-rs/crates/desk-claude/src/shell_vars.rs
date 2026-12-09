//! Переменные оболочки с точно известным значением: `W=/путь; cd $W`, `T=$(mktemp -d /tmp/x-XXXX); rsync ./ $T/`.
//!
//! Правила «в рамках проекта» ([`crate::autonomy`]) проверяют пути по тексту команды, и `$T/ws` без
//! значения — неизвестный путь (спросить). Здесь значение подставляется в текст до разбора, только если
//! оно известно наверняка:
//! * присваивание — отдельная команда верхнего уровня: не в `( … )`, `{ … }`, `if/for/while`, не после
//!   `&&`/`||`, не в конвейере и не в фоне; в команде одни присваивания (можно с `export`);
//! * значение — литерал без пробелов, `$`, `~`, `\`, кавычек внутри и `*?[`, или
//!   `$(mktemp [-d] /tmp/имя-XXX)` / `mktemp -p /tmp имя-XXX` (папка — сама временная папка, она есть
//!   всегда; вместо `XXX` остаётся шаблон — папка та же);
//! * имя больше нигде не встречается словом (повторное присваивание, `read`, `unset`, `for`, `export N`,
//!   `${#N}`…), а `$N` до присваивания нет; особые имена (`HOME`, `PWD`, `PATH`, `IFS`, `CDPATH`, только
//!   для чтения…) не трогаются;
//! * в команде нет here-doc, `case`, `eval`, `source`/`.`, присваивания `CDPATH`/`HOME`.
//!
//! Подставляются `$N` и `${N}` вне одинарных кавычек и `` `…` ``. Значение без пробелов и метасимволов,
//! поэтому подстановка в кавычках и без них одинакова, и оба прочтения [`crate::shell::readings`] видят
//! один и тот же текст.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::rules::strip_wrappers;
use crate::shell::{self, words};

/// Команда после подстановки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Expanded {
    pub text: String,
    /// Команда меняет `CDPATH`/`HOME` — куда ведут `cd x` и `~`, по тексту не узнать.
    pub risky_env: bool,
    /// Значения `HOME=` после подстановки (`HOME+=` — `$`): если все они во временной папке или в
    /// папке проекта, `~` ведёт туда же, и подмена не опасна (стенд с отдельным домом).
    pub home: Vec<String>,
    /// Есть `CDPATH=`: `cd x` ведёт неизвестно куда.
    pub cdpath: bool,
}

/// `heredoc` — тело here-doc идёт в оболочку ([`crate::shell::Stripped::to_shell`]).
pub(crate) fn expand(script: &str, heredoc: bool) -> Expanded {
    let cdpath = env_re(&CDPATH_RE, r"(?:CDPATH|cdpath)\+?=").is_match(script);
    let home_set = env_re(&HOME_RE, r"HOME\+?=").is_match(script);
    let text = if heredoc || cdpath || evaluates(script) { None } else { substitute(script) };
    let text = text.unwrap_or_else(|| script.to_string());
    let home = if home_set { home_values(&text) } else { Vec::new() };
    Expanded { text, risky_env: cdpath || home_set, home, cdpath }
}

static CDPATH_RE: OnceLock<Regex> = OnceLock::new();
static HOME_RE: OnceLock<Regex> = OnceLock::new();

fn env_re(cell: &'static OnceLock<Regex>, name: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(&format!(r"(?:^|[^A-Za-z0-9_$\{{]){name}")).expect("regex"))
}

/// Значения присваиваний `HOME=` (кавычки сняты); `HOME+=` — `$` (неизвестно).
fn home_values(text: &str) -> Vec<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r#"(?:^|[^A-Za-z0-9_$\{])HOME(\+?)=("[^"]*"|'[^']*'|[^\s;&|)]*)"#).expect("regex"));
    re.captures_iter(text)
        .map(|c| if c[1].is_empty() { c[2].trim_matches(|q| q == '"' || q == '\'').to_string() } else { "$".into() })
        .collect()
}

/// `$PWD` и `${PWD}` до первого `cd`/`pushd`/`popd` — текущая папка оболочки `pwd` (после них уже
/// другая). Нет подстановки, если `PWD` присваивают или папка не литерал.
pub(crate) fn with_pwd(script: &str, pwd: &str) -> String {
    static CD: OnceLock<Regex> = OnceLock::new();
    if !literal(pwd) || env_re(&PWD_RE, r"PWD\+?=").is_match(script) {
        return script.to_string();
    }
    let cut = CD.get_or_init(|| Regex::new(r"(?:^|[\s;&|({`])(?:cd|pushd|popd)(?:[\s;&|)`]|$)").expect("regex")).find(script).map_or(script.len(), |m| m.start());
    let Some(w) = walk(script) else { return script.to_string() };
    let mut out = String::with_capacity(script.len());
    let mut at = 0;
    for u in w.uses.iter().filter(|u| u.name == "PWD" && u.end <= cut) {
        out.push_str(&script[at..u.start]);
        out.push_str(pwd);
        at = u.end;
    }
    out.push_str(&script[at..]);
    out
}

static PWD_RE: OnceLock<Regex> = OnceLock::new();

/// Есть `eval`, `source` или `.`: текст дальше читает сама оболочка.
fn evaluates(script: &str) -> bool {
    shell::readings(script).iter().flatten().any(|seg| {
        let w = words(&strip_wrappers(&seg.raw));
        let mut it = w.iter().map(|x| x.trim_start_matches(['(', '{'])).filter(|x| !matches!(*x, "" | "then" | "do" | "else" | "elif" | "if" | "while" | "until" | "!" | "builtin" | "command" | "exec"));
        matches!(it.next(), Some("eval" | "source" | "."))
    })
}

/// Имена, значение которых задаёт или держит сама оболочка (bash и zsh).
const SPECIAL: &[&str] = &[
    "HOME", "PWD", "OLDPWD", "PATH", "IFS", "CDPATH", "ENV", "UID", "EUID", "GID", "EGID", "PPID", "RANDOM", "SRANDOM", "SECONDS", "LINENO", "HOSTNAME", "GROUPS", "FUNCNAME",
    "SHELLOPTS", "TMPDIR", "path", "cdpath", "fpath", "manpath", "module_path", "mailpath", "status", "pipestatus", "argv", "ARGC", "psvar", "signals", "TTY", "ERRNO", "HISTCMD",
];

fn special(name: &str) -> bool {
    SPECIAL.contains(&name) || name.starts_with("BASH") || name.starts_with("ZSH")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sep {
    Edge,
    Semi,
    And,
    Or,
    Pipe,
    Amp,
}

#[derive(Debug)]
struct Stmt {
    start: usize,
    end: usize,
    prev: Sep,
    next: Sep,
    /// Внутри `{ … }` или `if/for/while/until/select`.
    nested: bool,
}

/// `$N` / `${N}` в тексте.
#[derive(Debug)]
struct Use {
    start: usize,
    end: usize,
    name: String,
}

#[derive(Debug, Default)]
struct Walk {
    stmts: Vec<Stmt>,
    uses: Vec<Use>,
}

fn find(b: &[u8], from: usize, ch: u8) -> Option<usize> {
    b.get(from..)?.iter().position(|&c| c == ch).map(|p| from + p)
}

fn is_name(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c == b'_' || c.is_ascii_alphabetic()) && b.all(|c| c == b'_' || c.is_ascii_alphanumeric())
}

/// Команды верхнего уровня и подстановки переменных. `None` — разбор не сошёлся (незакрытые кавычки
/// и скобки, `case`): тогда ничего не подставляем.
fn walk(s: &str) -> Option<Walk> {
    let b = s.as_bytes();
    let n = b.len();
    let mut w = Walk::default();
    // Открытые `(` (подоболочка, `$(`) и `"`.
    let mut stack: Vec<u8> = Vec::new();
    let (mut brace, mut kw) = (0i32, 0i32);
    let (mut start, mut prev) = (0usize, Sep::Edge);
    let mut i = 0;
    while i < n {
        let c = b[i];
        let dq = stack.last() == Some(&b'"');
        match c {
            b'\\' => {
                i += 2;
                continue;
            }
            b'\'' if !dq => {
                i = find(b, i + 1, b'\'')? + 1;
                continue;
            }
            b'`' => {
                i = find(b, i + 1, b'`')? + 1;
                continue;
            }
            b'"' => {
                if dq {
                    stack.pop();
                } else {
                    stack.push(b'"');
                }
            }
            b'$' => match b.get(i + 1) {
                Some(b'(') => {
                    stack.push(b'(');
                    i += 2;
                    continue;
                }
                Some(b'{') => {
                    let close = find(b, i + 2, b'}')?;
                    let name = &s[i + 2..close];
                    if is_name(name) {
                        w.uses.push(Use { start: i, end: close + 1, name: name.to_string() });
                    }
                    i = close + 1;
                    continue;
                }
                Some(&x) if x == b'_' || x.is_ascii_alphabetic() => {
                    let mut j = i + 1;
                    while j < n && (b[j] == b'_' || b[j].is_ascii_alphanumeric()) {
                        j += 1;
                    }
                    w.uses.push(Use { start: i, end: j, name: s[i + 1..j].to_string() });
                    i = j;
                    continue;
                }
                _ => {}
            },
            _ if dq => {}
            b'(' => stack.push(b'('),
            b')' => {
                if stack.pop() != Some(b'(') {
                    return None;
                }
            }
            _ if !stack.is_empty() => {}
            b'#' if i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b';') => {
                i = find(b, i, b'\n').unwrap_or(n);
                continue;
            }
            b'{' if (i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b';' | b'&' | b'|')) && b.get(i + 1).is_none_or(|x| x.is_ascii_whitespace()) => brace += 1,
            b'}' if i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b';') => {
                brace -= 1;
                if brace < 0 {
                    return None;
                }
            }
            b';' | b'\n' | b'&' | b'|' => {
                let next = b.get(i + 1).copied();
                // `2>&1`, `&>f`, `>&2` — перенаправление, не разделитель.
                if c == b'&' && (next == Some(b'>') || (i > 0 && matches!(b[i - 1], b'>' | b'<'))) {
                    i += 1;
                    continue;
                }
                if c == b';' && next == Some(b';') {
                    return None;
                }
                let (sep, len) = match (c, next) {
                    (b'&', Some(b'&')) => (Sep::And, 2),
                    (b'|', Some(b'|')) => (Sep::Or, 2),
                    (b'|', Some(b'&')) => (Sep::Pipe, 2),
                    (b'|', _) => (Sep::Pipe, 1),
                    (b'&', _) => (Sep::Amp, 1),
                    _ => (Sep::Semi, 1),
                };
                prev = push_stmt(&mut w, s, (start, i), prev, sep, &mut kw, brace)?;
                i += len;
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if !stack.is_empty() || brace != 0 {
        return None;
    }
    push_stmt(&mut w, s, (start, n), prev, Sep::Edge, &mut kw, brace)?;
    Some(w)
}

/// Добавить команду; вернуть разделитель перед следующей. Пустая команда (`a &&⏎b`) не сбрасывает
/// условность: `b` по-прежнему после `&&`.
fn push_stmt(w: &mut Walk, s: &str, (start, end): (usize, usize), prev: Sep, next: Sep, kw: &mut i32, brace: i32) -> Option<Sep> {
    let text = s[start..end].trim();
    if text.is_empty() {
        return Some(if matches!(prev, Sep::Edge | Sep::Semi) { next } else { prev });
    }
    let first = text.split_whitespace().next().unwrap_or("");
    w.stmts.push(Stmt { start, end, prev, next, nested: brace > 0 || *kw > 0 });
    match first {
        "if" | "for" | "while" | "until" | "select" => *kw += 1,
        "fi" | "done" => *kw -= 1,
        "case" | "esac" => return None,
        _ => {}
    }
    Some(next)
}

/// Слова команды-присваивания: пробелы вне кавычек и `$( … )`.
fn split_words(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = None;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    for (i, &c) in b.iter().enumerate() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            b' ' | b'\t' | b'\n' if depth == 0 => {
                if let Some(st) = start.take() {
                    out.push(&s[st..i]);
                }
                continue;
            }
            b'\'' | b'"' | b'`' => quote = Some(c),
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        start.get_or_insert(i);
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

/// Литерал: буквы, цифры (в том числе не ASCII) и `_./+:@%,=-`.
fn literal(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|c| c >= 0x80 || c.is_ascii_alphanumeric() || b"_./+:@%,=-".contains(&c))
}

/// Значение присваивания, если оно известно.
fn value(raw: &str) -> Option<String> {
    let (inner, single) = match raw.as_bytes().first() {
        Some(&q @ (b'"' | b'\'')) if raw.len() >= 2 && raw.as_bytes()[raw.len() - 1] == q => (&raw[1..raw.len() - 1], q == b'\''),
        _ => (raw, false),
    };
    let sub = inner.strip_prefix("$(").and_then(|r| r.strip_suffix(')')).or_else(|| inner.strip_prefix('`').and_then(|r| r.strip_suffix('`')));
    match sub {
        Some(cmd) if !single => mktemp(cmd),
        Some(_) => None,
        None => literal(inner).then(|| inner.to_string()),
    }
}

/// `mktemp [-d] [-q] /tmp/имя-XXX` или `mktemp [-d] -p /tmp имя-XXX`: путь с шаблоном вместо имени.
/// Только прямо во временной папке: она есть всегда, иначе `mktemp` упадёт, переменная будет пустой,
/// и `rm -rf $T/*` станет `rm -rf /*`.
fn mktemp(cmd: &str) -> Option<String> {
    let w: Vec<&str> = cmd.split_whitespace().map(|a| a.trim_matches(|c| c == '"' || c == '\'')).collect();
    if w.first() != Some(&"mktemp") {
        return None;
    }
    let (mut dir, mut tmpl, mut suffix) = (None, None, "");
    let mut i = 1;
    while i < w.len() {
        let a = w[i];
        match a {
            "-d" | "--directory" | "-q" | "--quiet" | "-dq" | "-qd" => {}
            "-p" => {
                i += 1;
                dir = Some(*w.get(i)?);
            }
            _ if a.starts_with("--tmpdir=") => dir = Some(&a["--tmpdir=".len()..]),
            _ if a.starts_with("--suffix=") => suffix = &a["--suffix=".len()..],
            _ if a.starts_with('-') || tmpl.is_some() => return None,
            _ => tmpl = Some(a),
        }
        i += 1;
    }
    let tmpl = tmpl?;
    let (dir, name) = match dir {
        Some(d) => (d.trim_end_matches('/'), tmpl),
        None => tmpl.rsplit_once('/')?,
    };
    let ok = matches!(dir, "/tmp" | "/var/tmp") && !name.contains('/') && name.ends_with("XXX") && literal(name) && (suffix.is_empty() || literal(suffix));
    ok.then(|| format!("{dir}/{name}{suffix}"))
}

/// Сколько раз имя встречается словом (не после `$` и `${`): у известной переменной — один раз, в
/// самом присваивании.
fn bare_count(s: &str, name: &str) -> usize {
    let b = s.as_bytes();
    let mut count = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_' || b[i].is_ascii_alphanumeric() {
            let st = i;
            while i < b.len() && (b[i] == b'_' || b[i].is_ascii_alphanumeric()) {
                i += 1;
            }
            let after_dollar = st > 0 && (b[st - 1] == b'$' || (b[st - 1] == b'{' && st > 1 && b[st - 2] == b'$'));
            if &s[st..i] == name && !after_dollar {
                count += 1;
            }
        } else {
            i += 1;
        }
    }
    count
}

/// Текст с подставленными значениями; `None` — подставлять нечего или разбор не сошёлся.
fn substitute(s: &str) -> Option<String> {
    let w = walk(s)?;
    // Имя → (конец присваивания, значение); `None` — присвоено дважды.
    let mut known: HashMap<String, Option<(usize, String)>> = HashMap::new();
    for st in &w.stmts {
        if st.nested || !matches!(st.prev, Sep::Edge | Sep::Semi) || matches!(st.next, Sep::Pipe | Sep::Amp) {
            continue;
        }
        let text = s[st.start..st.end].trim();
        if text.contains('\\') {
            continue;
        }
        let words = split_words(text);
        let words = if words.first() == Some(&"export") { &words[1..] } else { &words[..] };
        let pairs: Option<Vec<(&str, Option<String>)>> = words
            .iter()
            .map(|word| {
                let (name, raw) = word.split_once('=')?;
                is_name(name).then(|| (name, value(raw)))
            })
            .collect();
        for (name, val) in pairs.unwrap_or_default() {
            let slot = known.entry(name.to_string()).or_insert(None);
            *slot = match (val, slot.is_some()) {
                (Some(v), false) => Some((st.end, v)),
                _ => None,
            };
        }
    }
    let known: HashMap<&str, (usize, &str)> = known
        .iter()
        .filter_map(|(name, v)| v.as_ref().map(|(end, val)| (name.as_str(), (*end, val.as_str()))))
        .filter(|(name, (end, _))| !special(name) && bare_count(s, name) == 1 && !w.uses.iter().any(|u| u.name == *name && u.start < *end))
        .collect();
    if known.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for u in &w.uses {
        if let Some((_, val)) = known.get(u.name.as_str()) {
            out.push_str(&s[at..u.start]);
            out.push_str(val);
            at = u.end;
        }
    }
    out.push_str(&s[at..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(s: &str) -> String {
        expand(s, shell::strip_heredocs(s).heredoc).text
    }

    #[test]
    fn literal_and_mktemp_values_are_substituted() {
        for (src, want) in [
            ("W=/w/x; S=a/src; cd $W && mkdir -p $S/private", "W=/w/x; S=a/src; cd /w/x && mkdir -p a/src/private"),
            ("T=$(mktemp -d /tmp/slvs-pub-XXXX); rsync -a ./ \"${T}/ws/\"", "T=$(mktemp -d /tmp/slvs-pub-XXXX); rsync -a ./ \"/tmp/slvs-pub-XXXX/ws/\""),
            ("export P=/tmp/a\ncat x > $P/y", "export P=/tmp/a\ncat x > /tmp/a/y"),
            ("T=`mktemp -p /tmp r.XXXXXX`; rm -rf $T", "T=`mktemp -p /tmp r.XXXXXX`; rm -rf /tmp/r.XXXXXX"),
            ("T=/tmp/x && rm -rf $T || echo $T", "T=/tmp/x && rm -rf /tmp/x || echo /tmp/x"),
            ("T=/tmp/x; bash -c 'rm -rf $T'", "T=/tmp/x; bash -c 'rm -rf $T'"),
        ] {
            assert_eq!(ex(src), want, "{src}");
        }
    }

    #[test]
    fn unknown_values_stay() {
        for src in [
            "rm -rf $T/y",
            "false && T=/tmp/x; rm -rf $T/y",
            "(T=/tmp/x); rm -rf $T/y",
            "{ T=/tmp/x; }; rm -rf $T/y",
            "if true; then T=/tmp/x; fi; rm -rf $T/y",
            "T=/tmp/x | true; rm -rf $T/y",
            "T=/tmp/x & rm -rf $T/y",
            "T=/tmp/x; T=/; rm -rf $T/y",
            "T=/tmp/x; read T; rm -rf $T/y",
            "T=/tmp/x; unset T; rm -rf $T/y",
            "rm -rf $T/y; T=/tmp/x",
            "T=\"$X/y\"; rm -rf $T",
            "T=~/x; rm -rf $T",
            "T=; rm -rf /$T",
            "T=$(mktemp -d); rm -rf $T",
            "T=$(mktemp -d /tmp/a834/x-XXXX); rm -rf $T/*",
            "T=$(mktemp -d -t x.XXXX); rm -rf $T",
            "PWD=/tmp/x; rm -rf $PWD",
            "T=/tmp/x; eval rm -rf $T",
            "T=/tmp/x; cat <<EOF\n$T\nEOF",
            "T=/tmp/x\ncase $T in a) rm -rf $T;; esac",
            "T=/tmp/x; echo \"unterminated $T",
        ] {
            assert_eq!(ex(src), src, "{src}");
        }
        assert!(expand("CDPATH=/home/u cd other", false).risky_env);
        // Свой дом стенда: подстановка идёт, значения `HOME=` видны правилам автономии.
        let e = expand("HOME=/tmp/h; T=/tmp/x; rm -rf $T", false);
        assert_eq!((e.text.as_str(), e.home.as_slice(), e.risky_env), ("HOME=/tmp/h; T=/tmp/x; rm -rf /tmp/x", &["/tmp/h".to_string()][..], true));
        assert_eq!(expand("HOME+=/x; ls", false).home, vec!["$".to_string()]);
        assert_eq!(with_pwd("W=$PWD/a; cd /tmp && echo \"${PWD}\" '$PWD'", "/w"), "W=/w/a; cd /tmp && echo \"${PWD}\" '$PWD'");
        assert!(!expand("echo $HOME", false).risky_env);
    }
}
