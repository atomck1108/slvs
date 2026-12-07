use super::*;

/// Кусок сообщения до разметки.
pub(super) enum Part {
    /// Короткая строка.
    Line(String),
    /// Длинный текст: ужимается под лимит.
    Long(String),
    /// Блок кода (`lang` — подсветка; пусто — без неё): ужимается под лимит.
    Code(&'static str, String),
}

use Part::{Code, Line, Long};

/// Собрать HTML в пределах [`BUDGET`]: короткие строки — как есть, длинным и коду — поровну остатка
/// (сначала короткие из них берут сколько нужно, остальным — больше).
pub(super) fn assemble(parts: Vec<Part>, known: &[&str]) -> String {
    let mut parts: Vec<Part> = parts
        .into_iter()
        .map(|p| match p {
            Line(s) => Line(mask(&s, known)),
            Long(s) => Long(mask(s.trim(), known)),
            Code(l, s) => Code(l, mask(s.trim_matches('\n'), known)),
        })
        .collect();
    let fixed = |parts: &[Part]| -> usize { parts.iter().map(|p| if let Line(s) = p { units(s) + 1 } else { 1 }).sum() };
    if fixed(&parts) > BUDGET / 2 {
        for p in parts.iter_mut() {
            if let Line(s) = p {
                *s = clip(s, 150);
            }
        }
    }
    let mut avail = BUDGET.saturating_sub(fixed(&parts));
    let mut flex: Vec<(usize, usize)> = parts
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Long(s) | Code(_, s) => Some((units(s), i)),
            Line(_) => None,
        })
        .collect();
    flex.sort();
    let mut left = flex.len();
    for (len, i) in flex {
        let share = avail / left.max(1);
        left -= 1;
        if let Long(s) | Code(_, s) = &mut parts[i] {
            if len > share {
                *s = shrink(s, share);
            }
            avail = avail.saturating_sub(units(s));
        }
    }
    parts
        .iter()
        .map(|p| match p {
            Line(s) | Long(s) => esc(s),
            Code(_, s) if s.trim().is_empty() => "<pre>(пусто)</pre>".to_string(),
            Code("", s) => format!("<pre>{}</pre>", esc(s)),
            Code(lang, s) => format!("<pre><code class=\"language-{lang}\">{}</code></pre>", esc(s)),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Пустая строка-разделитель.
pub(super) fn blank() -> Part {
    Line(String::new())
}
