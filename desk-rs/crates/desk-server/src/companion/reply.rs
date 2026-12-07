//! Теги компаньона в готовом ответе куратора, которые применяет сервер: `[affection:±N]`,
//! `[outfit:имя]`, `[bg:имя]` (реплики аватара `[say: …]` разбирает только веб, здесь их пропускаем). Правило то же, что у веба (`web/src/companion/tags.ts`): тег в начале
//! строки (после маркера списка или цитаты) или в её конце, вне блоков кода. Веб их прячет из ленты.

use std::sync::LazyLock;

use regex::Regex;

/// Любой тег компаньона (эмоции, движения и реплики тоже — чтобы цепочка тегов разбиралась целиком).
const TAG: &str = r"\[(neutral|happy|angry|sad|relaxed|surprised|motion:[a-z0-9_-]{1,40}|turn:[a-z0-9_-]{1,40}|outfit:[a-z0-9_-]{1,40}|bg:[a-z0-9_-]{1,40}|affection:[+-]?\d{1,3}|say:[^\[\]\n]{1,400})\]";

static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)^{TAG}[ \t]*")).expect("regex"));
static TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"(?i)[ \t]*{TAG}[ \t]*$")).expect("regex"));
static LEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[ \t]*(?:[-*+>][ \t]+|\d+[.)][ \t]+)?").expect("regex"));

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReplyTags {
    /// Все `[affection:…]` ответа по порядку (шаг ограничит `affection::step`).
    pub affection: Vec<i32>,
    /// Последний `[outfit:…]`.
    pub outfit: Option<String>,
    /// Последний `[bg:…]`.
    pub background: Option<String>,
}

impl ReplyTags {
    pub fn is_empty(&self) -> bool {
        self.affection.is_empty() && self.outfit.is_none() && self.background.is_none()
    }

    fn take(&mut self, tag: &str) {
        let tag = tag.to_ascii_lowercase();
        if let Some(n) = tag.strip_prefix("affection:") {
            if let Ok(n) = n.trim_start_matches('+').parse::<i32>() {
                self.affection.push(n);
            }
        } else if let Some(o) = tag.strip_prefix("outfit:") {
            self.outfit = Some(o.to_string());
        } else if let Some(b) = tag.strip_prefix("bg:") {
            self.background = Some(b.to_string());
        }
    }
}

pub fn parse(text: &str) -> ReplyTags {
    let mut out = ReplyTags::default();
    if !text.contains('[') {
        return out;
    }
    let mut fence = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let lead = LEAD.find(line).map(|m| m.end()).unwrap_or(0);
        let mut rest = &line[lead..];
        while let Some(c) = HEAD.captures(rest) {
            out.take(&c[1]);
            rest = &rest[c[0].len()..];
        }
        let mut tail = Vec::new();
        while let Some(c) = TAIL.captures(rest) {
            tail.push(c[1].to_string());
            rest = &rest[..rest.len() - c[0].len()];
        }
        for t in tail.iter().rev() {
            out.take(t);
        }
    }
    out
}

/// Реплики, движения, повороты, наряд, фон и симпатия в любом месте строки (эмоции — только в начале и конце).
static INLINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[ \t]?\[(motion:[a-z0-9_-]{1,40}|turn:[a-z0-9_-]{1,40}|outfit:[a-z0-9_-]{1,40}|bg:[a-z0-9_-]{1,40}|affection:[+-]?\d{1,3}|say:[^\[\]\n]{1,400})\]").expect("regex"));

/// Строка ответа мини-чата: движения, повороты, наряд и фон из середины строки — в её начало, симпатия — в
/// конец. Модель мини-чата пишет `[outfit:…]` посреди фразы, а [`parse`] и веб берут теги только с
/// краёв строки: наряд не менялся, тег был виден в тексте. Реплики `[say: …]` не трогает.
pub fn hoist(line: &str) -> String {
    let is_say = |tag: &str| tag.len() > 4 && tag[..4].eq_ignore_ascii_case("say:");
    // Теги, уже стоящие на краях строки, остаются как есть.
    let mut mid = line;
    while let Some(c) = HEAD.captures(mid) {
        mid = &mid[c[0].len()..];
    }
    while let Some(c) = TAIL.captures(mid) {
        mid = &mid[..mid.len() - c[0].len()];
    }
    let mut up = Vec::new();
    let mut down = Vec::new();
    for c in INLINE.captures_iter(mid).filter(|c| !is_say(&c[1])) {
        let t = format!("[{}]", &c[1]);
        if c[1].to_ascii_lowercase().starts_with("affection:") { down.push(t) } else { up.push(t) }
    }
    if up.is_empty() && down.is_empty() {
        return line.to_string();
    }
    let start = mid.as_ptr() as usize - line.as_ptr() as usize;
    let (head, tail) = (line[..start].trim_end(), line[start + mid.len()..].trim_start());
    let body = INLINE.replace_all(mid, |c: &regex::Captures| if is_say(&c[1]) { c[0].to_string() } else { String::new() });
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    [head.to_string(), up.join(" "), body, down.join(" "), tail.to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Текст ответа без тегов компаньона (для Telegram): правило то же, что у [`parse`], плюс реплики и
/// служебные теги внутри строки; строки только из тегов убираются. Ничего не осталось — реплики
/// `[say: …]` текстом.
pub fn strip(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut says: Vec<String> = Vec::new();
    let mut fence = false;
    let mut say = |tag: &str| {
        if tag.len() > 4 && tag[..4].eq_ignore_ascii_case("say:") {
            says.push(tag[4..].trim().to_string());
        }
    };
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            out.push(line.to_string());
            continue;
        }
        if fence || !line.contains('[') {
            out.push(line.to_string());
            continue;
        }
        let lead = LEAD.find(line).map(|m| m.end()).unwrap_or(0);
        let mut rest = &line[lead..];
        let mut had = false;
        while let Some(c) = HEAD.captures(rest) {
            say(&c[1]);
            rest = &rest[c[0].len()..];
            had = true;
        }
        while let Some(c) = TAIL.captures(rest) {
            say(&c[1]);
            rest = &rest[..rest.len() - c[0].len()];
            had = true;
        }
        for c in INLINE.captures_iter(rest) {
            say(&c[1]);
            had = true;
        }
        let rest = INLINE.replace_all(rest, "");
        if had && rest.trim().is_empty() {
            continue;
        }
        out.push(format!("{}{}", &line[..lead], rest));
    }
    let mut joined = String::new();
    let mut blank = 0;
    for l in out {
        blank = if l.trim().is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            joined.push_str(&l);
            joined.push('\n');
        }
    }
    let joined = joined.trim().to_string();
    if joined.is_empty() {
        says.join(" ")
    } else {
        joined
    }
}

#[cfg(test)]
mod strip_tests {
    use super::strip;

    #[test]
    fn strips_companion_tags() {
        let s = strip("[happy] [motion:wave] Готово, PR влит. [affection:+2]\n\n[say: мур, всё сделала]\n- [bg:night] пункт\n```\n[say: в коде]\n```\nИтог [outfit:maid] тут");
        assert_eq!(s, "Готово, PR влит.\n\n- пункт\n```\n[say: в коде]\n```\nИтог тут");
        assert_eq!(strip("[say: только реплика] [neutral]"), "только реплика");
        // Поворот всем телом — тоже тег компаньона: в Telegram его нет ни с края, ни посреди строки.
        assert_eq!(strip("[turn:back] Вот так? Смотри [turn:-45] сюда\n[turn:left]"), "Вот так? Смотри сюда");
    }

    #[test]
    fn turn_tag_parsed_and_hoisted() {
        // Цепочка тегов с поворотом разбирается целиком: наряд после него применяется.
        let t = super::parse("[turn:back][outfit:maid] Вот так?");
        assert_eq!(t.outfit.as_deref(), Some("maid"));
        assert!(t.affection.is_empty() && t.background.is_none(), "поворот сервер не применяет");
        // Мини-чат: поворот из середины строки — в её начало (веб берёт теги с краёв).
        assert_eq!(super::hoist("Хорошо, [turn:back] смотри [affection:+1] на спинку"), "[turn:back] Хорошо, смотри на спинку [affection:+1]");
    }
}
