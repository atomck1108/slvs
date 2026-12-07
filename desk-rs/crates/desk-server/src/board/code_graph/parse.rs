use std::sync::OnceLock;

use regex::Regex;

use super::*;

// ---------- разбор ----------

pub(super) struct Pats {
    rust: Vec<(Regex, &'static str)>,
    rust_impl: Regex,
    ts: Vec<(Regex, &'static str)>,
    ts_arrow: Regex,
    ts_method: Regex,
    gd: Vec<(Regex, &'static str)>,
    py: Vec<(Regex, &'static str)>,
    c: Vec<(Regex, &'static str)>,
    c_fn: Regex,
    go: Vec<(Regex, &'static str)>,
    pub(super) word: Regex,
}

fn re(s: &str) -> Regex {
    Regex::new(s).expect("шаблон графа кода")
}

pub(super) fn pats() -> &'static Pats {
    static P: OnceLock<Pats> = OnceLock::new();
    P.get_or_init(|| {
        let vis = r"(?:pub(?:\([^)]*\))?\s+)?";
        Pats {
            rust: vec![
                (re(&format!(r#"^{vis}(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_]\w*)"#)), "fn"),
                (re(&format!(r"^{vis}struct\s+([A-Za-z_]\w*)")), "struct"),
                (re(&format!(r"^{vis}enum\s+([A-Za-z_]\w*)")), "enum"),
                (re(&format!(r"^{vis}(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)")), "trait"),
                (re(&format!(r"^{vis}union\s+([A-Za-z_]\w*)")), "union"),
                (re(&format!(r"^{vis}type\s+([A-Za-z_]\w*)")), "type"),
                (re(&format!(r"^{vis}mod\s+([A-Za-z_]\w*)")), "mod"),
                (re(r"^macro_rules!\s*([A-Za-z_]\w*)"), "macro"),
                (re(&format!(r"^{vis}(?:const|static)\s+(?:mut\s+)?([A-Z_][A-Z0-9_]*)\s*:")), "const"),
            ],
            rust_impl: re(r"^(?:unsafe\s+)?impl\b(?:\s*<[^{]*?>)?\s+(.+?)\s*(?:\bwhere\b.*)?\{?\s*$"),
            ts: vec![
                (re(r"^(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)"), "fn"),
                (re(r"^(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)"), "class"),
                (re(r"^(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][\w$]*)"), "interface"),
                (re(r"^(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<[^=]*>)?\s*="), "type"),
                (re(r"^(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)"), "enum"),
            ],
            ts_arrow: re(r"^(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(.*)$"),
            ts_method: re(r"^(?:(?:public|private|protected|static|async|readonly|override|get|set)\s+)*([A-Za-z_$][\w$]*)\s*(?:<[^>(]*>)?\s*\([^;]*$"),
            gd: vec![
                (re(r"^(?:static\s+)?func\s+([A-Za-z_]\w*)"), "func"),
                (re(r"^class_name\s+([A-Za-z_]\w*)"), "class_name"),
                (re(r"^class\s+([A-Za-z_]\w*)"), "class"),
                (re(r"^signal\s+([A-Za-z_]\w*)"), "signal"),
                (re(r"^enum\s+([A-Za-z_]\w*)"), "enum"),
                (re(r"^const\s+([A-Za-z_]\w*)"), "const"),
                (re(r"^(?:@\w+(?:\([^)]*\))?\s+)*var\s+([A-Za-z_]\w*)"), "var"),
            ],
            py: vec![(re(r"^(?:async\s+)?def\s+([A-Za-z_]\w*)"), "fn"), (re(r"^class\s+([A-Za-z_]\w*)"), "class")],
            c: vec![
                (re(r"^namespace\s+([A-Za-z_]\w*)"), "namespace"),
                (re(r"^(?:template\s*<.*>\s*)?(?:typedef\s+)?(?:class|struct|union)\s+(?:\w+\s+)*?([A-Za-z_]\w*)\s*(?:final\s*)?(?::[^;{]*)?\{?\s*$"), "class"),
                (re(r"^(?:typedef\s+)?enum(?:\s+class|\s+struct)?\s+([A-Za-z_]\w*)\s*(?::[^;{]*)?\{?\s*$"), "enum"),
                (re(r"^#\s*define\s+([A-Za-z_]\w*)"), "macro"),
            ],
            c_fn: re(r"^(?:[\w:<>,\*&~]+\s+[\*&]*)*((?:[A-Za-z_]\w*::)*~?[A-Za-z_]\w*)\s*\([^;]*\)?\s*(?:const)?\s*(?:noexcept)?\s*(?:override|final)?\s*(?:->\s*[\w:<>]+\s*)?\{?\s*$"),
            go: vec![(re(r"^func\s+(?:\(([^)]*)\)\s*)?([A-Za-z_]\w*)"), "func"), (re(r"^type\s+([A-Za-z_]\w*)"), "type")],
            word: re(r"[A-Za-z_][A-Za-z0-9_]*"),
        }
    })
}

const KEYWORDS: [&str; 22] = [
    "if", "for", "while", "switch", "catch", "return", "else", "case", "do", "sizeof", "new", "delete", "match", "loop", "throw", "typeof", "await", "function", "constructor", "super", "with", "elif",
];

/// Состояние сканера скобок между строками.
#[derive(Clone, Copy, PartialEq)]
enum Scan {
    Code,
    Block,
    Str(u8),
}

/// По строкам: глубина `{}` в начале строки, наибольшая глубина в строке и была ли `;` на глубине начала.
struct Depths {
    before: Vec<i32>,
    max: Vec<i32>,
    semi: Vec<bool>,
}

fn depths(lines: &[&str], lang: Lang) -> Depths {
    let mut d = Depths { before: Vec::with_capacity(lines.len()), max: Vec::with_capacity(lines.len()), semi: Vec::with_capacity(lines.len()) };
    let mut depth = 0i32;
    let mut paren = 0i32;
    let mut st = Scan::Code;
    let char_lits = matches!(lang, Lang::Rust | Lang::C | Lang::Go);
    for line in lines {
        d.before.push(depth);
        let start = depth;
        let mut mx = depth;
        let mut semi = false;
        let b = line.as_bytes();
        let mut i = 0;
        if let Scan::Str(q) = st {
            if q != b'`' && q != b'"' {
                st = Scan::Code;
            }
        }
        while i < b.len() {
            let c = b[i];
            match st {
                Scan::Block => {
                    if c == b'*' && b.get(i + 1) == Some(&b'/') {
                        st = Scan::Code;
                        i += 1;
                    }
                }
                Scan::Str(q) => {
                    if c == b'\\' {
                        i += 1;
                    } else if c == q {
                        st = Scan::Code;
                    }
                }
                Scan::Code => match c {
                    b'/' if b.get(i + 1) == Some(&b'/') => break,
                    b'/' if b.get(i + 1) == Some(&b'*') => {
                        st = Scan::Block;
                        i += 1;
                    }
                    b'"' | b'`' => st = Scan::Str(c),
                    b'\'' if !char_lits => st = Scan::Str(c),
                    b'\'' => {
                        // Символьный литерал ('x', '\n', '\u{..}') или время жизни ('a) — его пропускаем.
                        if b.get(i + 1) == Some(&b'\\') {
                            if let Some(k) = b[i + 2..].iter().take(10).position(|&x| x == b'\'') {
                                i += k + 2;
                            }
                        } else if b.get(i + 2) == Some(&b'\'') {
                            i += 2;
                        } else if let Some(k) = line[i + 1..].char_indices().nth(1).filter(|(_, ch)| *ch == '\'').map(|(k, _)| k) {
                            i += k + 1; // многобайтный символ: 'я'
                        }
                    }
                    b'{' => {
                        depth += 1;
                        mx = mx.max(depth);
                    }
                    b'}' => depth = (depth - 1).max(0),
                    b'(' | b'[' => paren += 1,
                    b')' | b']' => paren = (paren - 1).max(0),
                    b';' if depth == start && paren == 0 => semi = true,
                    _ => {}
                },
            }
            i += 1;
        }
        // Обычная строка в одинарных кавычках через перенос не идёт.
        if matches!(st, Scan::Str(b'\'')) {
            st = Scan::Code;
        }
        d.max.push(mx);
        d.semi.push(semi);
    }
    d
}

fn indent(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

/// Конец блока, начатого строкой `i` (0-based), включительно.
fn block_end(lines: &[&str], d: &Depths, i: usize, lang: Lang) -> usize {
    if lang.indent_based() {
        let ind = indent(lines[i]);
        let mut last = i;
        for (k, l) in lines.iter().enumerate().skip(i + 1) {
            let t = l.trim();
            if t.is_empty() || (t.starts_with('#') && indent(l) <= ind) {
                continue;
            }
            if indent(l) <= ind {
                break;
            }
            last = k;
        }
        return last;
    }
    let base = d.before[i];
    for k in i..lines.len().min(i + 16) {
        if d.max[k] > base {
            for j in k..lines.len() {
                let after = d.before.get(j + 1).copied().unwrap_or(0);
                if after <= base {
                    return j;
                }
            }
            return lines.len() - 1;
        }
        if d.semi[k] {
            return k;
        }
    }
    i
}

/// Сигнатура: строка определения и продолжение до `{`/`;`/`:` (до 4 строк, 200 символов).
fn signature(lines: &[&str], i: usize, lang: Lang) -> String {
    let mut s = String::new();
    for l in lines.iter().skip(i).take(4) {
        let t = l.trim();
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(t);
        let done = if lang.indent_based() { t.ends_with(':') } else { t.contains('{') || t.ends_with(';') || t.ends_with(',') && i == 0 };
        if done || s.len() > 200 {
            break;
        }
    }
    let s = s.trim_end_matches('{').trim_end();
    clip_chars(s, 200)
}

pub(super) fn clip_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        None => s.to_string(),
        Some((end, _)) => format!("{}…", &s[..end]),
    }
}

fn impl_target(head: &str) -> String {
    let t = head.rsplit_once(" for ").map(|(_, t)| t).unwrap_or(head);
    let t = t.split('<').next().unwrap_or(t).trim().trim_start_matches('&').trim_start_matches("dyn ");
    t.rsplit("::").next().unwrap_or(t).trim().to_string()
}

/// Символы файла.
pub fn parse(src: &str, lang: Lang) -> Vec<Sym> {
    let p = pats();
    let lines: Vec<&str> = src.lines().collect();
    let d = depths(&lines, lang);
    let mut raw: Vec<(usize, &'static str, String, Option<String>)> = vec![];
    let mut in_block = false;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        // Строка внутри многострочного комментария /* … */ (грубо: по её началу).
        if in_block {
            if t.contains("*/") {
                in_block = false;
            }
            continue;
        }
        if t.starts_with("/*") && !t.contains("*/") {
            in_block = true;
            continue;
        }
        if t.is_empty() || t.starts_with("//") || t.starts_with('*') || (lang.indent_based() && t.starts_with('#')) {
            continue;
        }
        let t = t.trim_start_matches("export default ").trim_start();
        let hit = |list: &Vec<(Regex, &'static str)>| list.iter().find_map(|(r, k)| r.captures(t).map(|c| (*k, c[c.len() - 1].to_string())));
        match lang {
            Lang::Rust => {
                if let Some((k, n)) = hit(&p.rust) {
                    raw.push((i, k, n, None));
                } else if let Some(c) = p.rust_impl.captures(t) {
                    raw.push((i, "impl", impl_target(&c[1]), None));
                }
            }
            Lang::Ts => {
                if let Some((k, n)) = hit(&p.ts) {
                    raw.push((i, k, n, None));
                } else if let Some(c) = p.ts_arrow.captures(t) {
                    let rest = c[2].trim_start();
                    let func = rest.starts_with("function") || rest.contains("=>") || rest.starts_with("async");
                    if func {
                        raw.push((i, "fn", c[1].to_string(), None));
                    } else if indent(line) == 0 {
                        raw.push((i, "const", c[1].to_string(), None));
                    }
                } else if indent(line) > 0 && t.trim_end().ends_with('{') {
                    if let Some(c) = p.ts_method.captures(t) {
                        if !KEYWORDS.contains(&&c[1]) {
                            raw.push((i, "method", c[1].to_string(), None));
                        }
                    }
                }
            }
            Lang::Gd => {
                if let Some((k, n)) = hit(&p.gd) {
                    let top = indent(line) == 0;
                    if top || matches!(k, "func" | "class" | "signal" | "enum") {
                        raw.push((i, k, n, None));
                    }
                }
            }
            Lang::Py => {
                if let Some((k, n)) = hit(&p.py) {
                    raw.push((i, k, n, None));
                }
            }
            Lang::Go => {
                if let Some(c) = p.go[0].0.captures(t) {
                    let recv = c.get(1).map(|r| r.as_str().split_whitespace().last().unwrap_or("").trim_start_matches('*').to_string()).filter(|r| !r.is_empty());
                    raw.push((i, "func", c[2].to_string(), recv));
                } else if let Some(c) = p.go[1].0.captures(t) {
                    raw.push((i, "type", c[1].to_string(), None));
                }
            }
            Lang::C => {
                if let Some((k, n)) = hit(&p.c) {
                    if !t.trim_end().ends_with(';') {
                        raw.push((i, k, n, None));
                    }
                } else if !t.trim_end().ends_with(';') && !t.starts_with('#') {
                    if let Some(c) = p.c_fn.captures(t) {
                        let full = c[1].to_string();
                        let (parent, name) = match full.rsplit_once("::") {
                            Some((a, b)) => (Some(a.rsplit("::").next().unwrap_or(a).to_string()), b.to_string()),
                            None => (None, full),
                        };
                        let first = t.split(|ch: char| !ch.is_alphanumeric() && ch != '_').next().unwrap_or("");
                        if !KEYWORDS.contains(&name.as_str()) && !KEYWORDS.contains(&first) && t.contains('(') {
                            raw.push((i, "fn", name, parent));
                        }
                    }
                }
            }
        }
    }
    let mut syms: Vec<Sym> = raw
        .into_iter()
        .map(|(i, kind, name, parent)| {
            let end = if matches!(kind, "class_name" | "signal") { i } else { block_end(&lines, &d, i, lang) };
            Sym { name, kind, line: i as u32 + 1, end: end as u32 + 1, sig: signature(&lines, i, lang), parent }
        })
        .collect();
    // C/C++: прототип без тела — не определение.
    if lang == Lang::C {
        syms.retain(|s| s.kind != "fn" || s.end > s.line || s.sig.contains('{'));
    }
    // Родитель — самый внутренний контейнер, в который символ попадает.
    let containers: Vec<(u32, u32, String)> = syms.iter().filter(|s| CONTAINERS.contains(&s.kind)).map(|s| (s.line, s.end, s.name.clone())).collect();
    for s in syms.iter_mut() {
        if s.parent.is_some() {
            continue;
        }
        s.parent = containers.iter().filter(|(a, b, _)| *a < s.line && s.line <= *b).min_by_key(|(a, b, _)| b - a).map(|(_, _, n)| n.clone());
        if s.kind == "fn" && s.parent.is_some() && lang == Lang::Rust {
            s.kind = "method";
        }
        if lang == Lang::Gd && s.kind == "func" && indent(lines[s.line as usize - 1]) > 0 && s.parent.is_none() {
            s.kind = "inner";
        }
    }
    // Метод в TS — только внутри класса; функция-стрелка внутри функции остаётся (вложенные обработчики).
    syms.retain(|s| s.kind != "method" || s.parent.is_some() || lang != Lang::Ts);
    syms.retain(|s| s.kind != "inner");
    syms
}
