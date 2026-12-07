use super::*;

// ---------- сообщения кураторов ----------

pub(super) fn fence_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Строка Markdown вне блока кода: `код`, **жирный**, ссылки http(s), заголовки, маркеры списка.
fn md_line(line: &str) -> String {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s{0,3}#{1,6}\s+(.*?)\s*#*\s*$").unwrap());
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)[-*+]\s+").unwrap());
    static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*([^*\n]+?)\*\*").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[([^\]\n]+)\]\((https?://[^)\s"]+)\)"#).unwrap());
    let inline = |s: &str| -> String {
        let parts: Vec<&str> = s.split('`').collect();
        let n = parts.len();
        let mut out = String::new();
        for (i, p) in parts.iter().enumerate() {
            // Непарная последняя «`» — просто символ.
            if i % 2 == 1 && !(n.is_multiple_of(2) && i == n - 1) {
                let _ = write!(out, "<code>{}</code>", esc(p));
            } else {
                if i % 2 == 1 {
                    out.push('`');
                }
                let e = esc(p);
                let e = BOLD.replace_all(&e, "<b>$1</b>");
                out.push_str(&LINK.replace_all(&e, "<a href=\"$2\">$1</a>"));
            }
        }
        out
    };
    if let Some(c) = HEADING.captures(line) {
        return format!("<b>{}</b>", inline(&c[1]));
    }
    let line = BULLET.replace(line, "$1• ");
    inline(&line)
}

/// Markdown куратора → HTML Telegram (`parse_mode: HTML`): только безопасное подмножество, всё
/// остальное — экранированным текстом. Блоки кода — `<pre>`.
pub fn md_html(md: &str) -> String {
    let mut out = String::new();
    let mut fence = false;
    let mut sep = false;
    for line in md.lines() {
        if fence_line(line) {
            if fence {
                out.push_str("</pre>");
            } else {
                if sep {
                    out.push('\n');
                }
                out.push_str("<pre>");
            }
            fence = !fence;
            sep = !fence;
            continue;
        }
        if sep {
            out.push('\n');
        }
        sep = true;
        out.push_str(&if fence { esc(line) } else { md_line(line) });
    }
    if fence {
        out.push_str("</pre>");
    }
    out
}

/// Нарезать Markdown на части не длиннее `n` единиц Telegram: по строкам, блок кода на границе
/// закрывается и открывается заново, слишком длинная строка режется посимвольно.
pub fn chunks(md: &str, n: usize) -> Vec<String> {
    let n = n.max(64);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut fence: Option<String> = None;
    for line in md.lines() {
        let mut pieces = Vec::new();
        let mut piece = String::new();
        let mut used = 0;
        for c in line.chars() {
            if used + c.len_utf16() > n - 16 {
                pieces.push(std::mem::take(&mut piece));
                used = 0;
            }
            used += c.len_utf16();
            piece.push(c);
        }
        pieces.push(piece);
        for p in pieces {
            let close = if fence.is_some() { 4 } else { 0 };
            if !cur.is_empty() && units(&cur) + 1 + units(&p) + close > n {
                if fence.is_some() {
                    cur.push_str("\n```");
                }
                out.push(std::mem::take(&mut cur));
                if let Some(f) = &fence {
                    cur.push_str(f);
                }
            }
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(&p);
            if fence_line(&p) {
                fence = fence.is_none().then(|| p.trim().to_string());
            }
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}
