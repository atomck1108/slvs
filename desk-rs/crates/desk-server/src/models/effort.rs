//! Уровень рассуждения (`--effort`) для выбранной модели. У Claude это флаг CLI; у части моделей
//! прокси уровень — отдельный id (`gpt-5.6-sol-high`, `grok-4-fast-reasoning`); остальным он не
//! применяется — флаг не передаём, карточка честно это пишет.

/// Уровни, которые принимают куратор и панель (как `--effort` Claude Code).
pub const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Уровень из ввода: `Low` → `low`, `extra-high` → `xhigh`; пусто, `board`, `default` и мусор — `None`.
pub fn level(s: &str) -> Option<&'static str> {
    let s = s.trim().to_ascii_lowercase();
    let s = if s == "extra-high" { "xhigh".to_string() } else { s };
    LEVELS.iter().find(|l| **l == s).copied()
}

/// Как уровень лёг на модель.
#[derive(Debug, Clone, PartialEq)]
pub enum Applied {
    /// `--effort=<уровень>` (Claude).
    Flag(&'static str),
    /// Взят id варианта модели с этим уровнем; флаг не передаётся.
    Variant(String),
    /// Не применяется: флаг не передаётся, модель та же.
    Skip,
}

impl Applied {
    /// Строка для карточки задачи.
    pub fn note(&self, model: Option<&str>) -> String {
        match self {
            Applied::Flag(l) => format!("--effort={l}"),
            Applied::Variant(id) => format!("вариант модели {id}"),
            Applied::Skip => format!("не применяется к {}", model.unwrap_or("модели")),
        }
    }
}

/// Суффиксы уровня в id и их сила (как в `name.rs`: `medium` и без суффикса — 2).
const SUFFIXES: [(&str, u8); 10] = [
    ("extra-high", 4),
    ("non-reasoning", 0),
    ("reasoning", 3),
    ("xhigh", 4),
    ("max", 5),
    ("high", 3),
    ("medium", 2),
    ("low", 1),
    ("minimal", 1),
    ("none", 0),
];

/// `gpt-5.6-sol-xhigh-fast` → (`gpt-5.6-sol`, fast, Some(`xhigh`)).
fn split(id: &str) -> (String, bool, Option<&'static str>) {
    let mut s = id.to_ascii_lowercase();
    let mut fast = false;
    let mut suffix = None;
    for _ in 0..2 {
        if !fast {
            if let Some(b) = s.strip_suffix("-fast") {
                s = b.to_string();
                fast = true;
                continue;
            }
        }
        if suffix.is_none() {
            if let Some((suf, b)) = SUFFIXES.iter().find_map(|(x, _)| s.strip_suffix(&format!("-{x}")).map(|b| (*x, b.to_string()))) {
                s = b;
                suffix = Some(suf);
                continue;
            }
        }
        break;
    }
    (s, fast, suffix)
}

fn rank(suffix: Option<&str>) -> u8 {
    suffix.and_then(|x| SUFFIXES.iter().find(|(s, _)| *s == x)).map_or(2, |(_, r)| *r)
}

/// Модель, которой `--effort` передаётся флагом: Claude (подписка, Claude Code по умолчанию или
/// Claude через маршрут).
pub fn takes_flag(model: Option<&str>) -> bool {
    desk_claude::model_env::is_claude_subscription(model) || model.is_some_and(|m| super::family_of(m) == "claude")
}

/// Как применить уровень `level` к модели `model` при списке моделей прокси `ids`. `explicit` —
/// уровень задан задаче или куратору; уровень доски по умолчанию модель не меняет (явно выбранный
/// `…-xhigh` остаётся).
pub fn apply(model: Option<&str>, level: &'static str, ids: &[String], explicit: bool) -> Applied {
    if takes_flag(model) {
        return Applied::Flag(level);
    }
    let Some(model) = model.filter(|_| explicit) else { return Applied::Skip };
    variant(model, level, ids).map_or(Applied::Skip, Applied::Variant)
}

/// id варианта той же модели с ближайшим уровнем (при равенстве — дешевле). Семья считается с
/// вариантами, только если у неё есть суффикс уровня кроме `max` (`qwen3-max` — отдельная модель).
fn variant(model: &str, level: &str, ids: &[String]) -> Option<String> {
    let (base, fast, _) = split(model);
    let family: Vec<(&String, Option<&'static str>)> = ids
        .iter()
        .filter_map(|id| {
            let (b, f, suf) = split(id);
            (b == base && f == fast).then_some((id, suf))
        })
        .collect();
    if !family.iter().any(|(_, s)| s.is_some_and(|s| s != "max")) {
        return None;
    }
    let want = rank(Some(level));
    family
        .into_iter()
        .min_by_key(|(_, s)| {
            let r = rank(*s);
            (r.abs_diff(want), r, *s != Some(level))
        })
        .map(|(id, _)| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn levels() {
        assert_eq!(level(" High "), Some("high"));
        assert_eq!(level("extra-high"), Some("xhigh"));
        assert_eq!(level("board"), None);
        assert_eq!(level(""), None);
    }

    #[test]
    fn claude_takes_flag() {
        for m in [None, Some("claude-sonnet-4-6"), Some("opus"), Some("bothub/claude-opus-4.7")] {
            assert_eq!(apply(m, "low", &[], true), Applied::Flag("low"), "{m:?}");
        }
    }

    #[test]
    fn picks_variant() {
        let list = ids(&["gpt-5.6-sol-low", "gpt-5.6-sol-medium", "gpt-5.6-sol-high", "gpt-5.6-sol-xhigh", "gpt-5.6-sol-high-fast", "gpt-5.6"]);
        assert_eq!(apply(Some("gpt-5.6-sol-high"), "low", &list, true), Applied::Variant("gpt-5.6-sol-low".into()));
        assert_eq!(apply(Some("gpt-5.6-sol-medium"), "xhigh", &list, true), Applied::Variant("gpt-5.6-sol-xhigh".into()));
        // max нет — ближайший xhigh; быстрые — только среди быстрых.
        assert_eq!(apply(Some("gpt-5.6-sol-low"), "max", &list, true), Applied::Variant("gpt-5.6-sol-xhigh".into()));
        assert_eq!(apply(Some("gpt-5.6-sol-high-fast"), "low", &list, true), Applied::Variant("gpt-5.6-sol-high-fast".into()));
        let grok = ids(&["grok-4-fast-reasoning", "grok-4-fast-non-reasoning"]);
        assert_eq!(apply(Some("grok-4-fast-reasoning"), "low", &grok, true), Applied::Variant("grok-4-fast-non-reasoning".into()));
        assert_eq!(apply(Some("grok-4-fast-non-reasoning"), "high", &grok, true), Applied::Variant("grok-4-fast-reasoning".into()));
        let cursor = ids(&["cursor-grok-4.6", "cursor-grok-4.6-high"]);
        assert_eq!(apply(Some("cursor-grok-4.6-high"), "medium", &cursor, true), Applied::Variant("cursor-grok-4.6".into()));
    }

    #[test]
    fn skips_without_variants() {
        let list = ids(&["qwen3-max", "qwen3", "grok-4.6", "kimi-k3-max"]);
        assert_eq!(apply(Some("qwen3-max"), "low", &list, true), Applied::Skip);
        assert_eq!(apply(Some("grok-4.6"), "high", &list, true), Applied::Skip);
        // Уровень доски явно выбранную модель не подменяет.
        let gpt = ids(&["gpt-5.6-sol-low", "gpt-5.6-sol-xhigh"]);
        assert_eq!(apply(Some("gpt-5.6-sol-xhigh"), "low", &gpt, false), Applied::Skip);
        assert_eq!(Applied::Skip.note(Some("grok-4.6")), "не применяется к grok-4.6");
    }
}
