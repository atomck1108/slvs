//! Служебные блоки, которые панель кладёт в начало сообщения куратору и агенту задачи доски:
//! «передача дел» после смены модели, сжатия или перезапуска, план агента (приоритет хода) и
//! состояние компаньона куратора (симпатия, открытые движения, наряды).
//! Модель их видит; в ленте чата (и при чтении истории из транскрипта) они не показываются.

use std::borrow::Cow;

pub const PLAN_OPEN: &str = "[ТВОЙ ПЛАН — приоритет]";
pub const PLAN_CLOSE: &str = "[/ПЛАН]";
pub const HANDOFF_OPEN: &str = "[S.L.V.S. — передача дел]";
pub const HANDOFF_CLOSE: &str = "[/передача дел]";
pub const COMPANION_OPEN: &str = "[КОМПАНЬОН]";
pub const COMPANION_CLOSE: &str = "[/КОМПАНЬОН]";

/// Текст без служебных блоков (и пустых строк после них).
pub fn strip(raw: &str) -> Cow<'_, str> {
    if !raw.contains(PLAN_OPEN) && !raw.contains(HANDOFF_OPEN) && !raw.contains(COMPANION_OPEN) {
        return Cow::Borrowed(raw);
    }
    let mut s = raw.to_string();
    for (open, close) in [(HANDOFF_OPEN, HANDOFF_CLOSE), (PLAN_OPEN, PLAN_CLOSE), (COMPANION_OPEN, COMPANION_CLOSE)] {
        while let Some(a) = s.find(open) {
            let Some(rel) = s[a..].find(close) else { break };
            let end = a + rel + close.len();
            let tail = s[end..].trim_start_matches(['\n', '\r', ' ']).to_string();
            s = format!("{}{}", &s[..a], tail);
        }
    }
    Cow::Owned(s.trim_start().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_blocks_and_keeps_message() {
        let raw = format!("{HANDOFF_OPEN}\nсостояние\n{HANDOFF_CLOSE}\n\n{PLAN_OPEN}\n● 1. Починить доску\n{PLAN_CLOSE}\n\nпривет");
        assert_eq!(strip(&raw), "привет");
        assert_eq!(strip("просто текст"), "просто текст");
        let twice = format!("{PLAN_OPEN}\nа\n{PLAN_CLOSE}\n\n{PLAN_OPEN}\nб\n{PLAN_CLOSE}\nтекст");
        assert_eq!(strip(&twice), "текст");
        let companion = format!("{PLAN_OPEN}\nа\n{PLAN_CLOSE}\n\n{COMPANION_OPEN}\nAffection 40/100\n{COMPANION_CLOSE}\n\nпривет");
        assert_eq!(strip(&companion), "привет", "блок компаньона тоже не виден в ленте");
    }
}
