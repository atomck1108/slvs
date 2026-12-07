use once_cell::sync::Lazy;
use regex::Regex;

use super::ProgressItem;

fn heading_level(line: &str) -> usize {
    line.chars().take_while(|&c| c == '#').count()
}

/// Пункты плана: нумерованные и маркированные строки верхнего уровня (под заголовком
/// «Plan»/«План», если он есть); `- [x]` — сделано.
pub fn plan_steps(md: &str) -> Vec<ProgressItem> {
    static ITEM: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:\d+[.)]|[-*+])\s+(?:\[([ xX])\]\s+)?(.+)$").unwrap());
    static HEAD: Lazy<Regex> = Lazy::new(|| Regex::new(r"^#{1,6}\s+(.*)$").unwrap());
    let lines: Vec<&str> = md.lines().collect();
    // Раздел плана: от заголовка «Plan»/«План»/«Шаги»/«Steps» до заголовка того же или старшего уровня.
    let mut range = 0..lines.len();
    for (i, l) in lines.iter().enumerate() {
        if let Some(c) = HEAD.captures(l) {
            let title = c[1].to_lowercase();
            if ["plan", "план", "шаги", "steps", "implementation"].iter().any(|k| title.contains(k)) {
                let level = heading_level(l);
                let end = lines[i + 1..]
                    .iter()
                    .position(|n| HEAD.is_match(n) && heading_level(n) <= level)
                    .map(|p| i + 1 + p)
                    .unwrap_or(lines.len());
                range = i + 1..end;
                break;
            }
        }
    }
    let mut in_code = false;
    let mut items = Vec::new();
    for l in &lines[range] {
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code || l.starts_with(' ') || l.starts_with('\t') {
            continue;
        }
        if let Some(c) = ITEM.captures(l) {
            let done = c.get(1).is_some_and(|m| m.as_str().eq_ignore_ascii_case("x"));
            let text = c[2].trim().trim_matches('*').trim().to_string();
            items.push(ProgressItem { text, status: if done { "completed".into() } else { "pending".into() } });
        }
    }
    items
}

/// Последняя строка `ПРОГРЕСС: N% — заметка` (или `PROGRESS:`) вне блоков и строк кода.
pub fn parse_marker(text: &str) -> Option<(u8, Option<String>)> {
    static MARK: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r"(?i)^\s*(?:[>*_\-]\s*)*(?:\*\*|__)?(?:прогресс|progress)(?:\*\*|__)?\s*[:：]\s*(?:\*\*|__)?\s*(\d{1,3})\s*%(?:\*\*|__)?\s*(?:[—–\-:]+\s*(.*?))?\s*$",
        )
        .unwrap()
    });
    let mut in_code = false;
    let mut found = None;
    for l in text.lines() {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || l.starts_with("    ") || l.starts_with('\t') || t.starts_with('`') {
            continue;
        }
        if let Some(c) = MARK.captures(l) {
            let Ok(n) = c[1].parse::<u16>() else { continue };
            let note = c.get(2).map(|m| m.as_str().trim().trim_end_matches(['*', '_']).trim().to_string()).filter(|s| !s.is_empty());
            found = Some((n.min(100) as u8, note));
        }
    }
    found
}
