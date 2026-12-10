//! Язык интерфейса (ru/en): выбор в настройках (`ui.lang`) или по локали системы.
//!
//! Тексты сервера, которые видит пользователь, выбираются парой [`Lang::tr`] — словарь не нужен:
//! строк немного, и обе стороны видны рядом. Тексты для моделей (промпты) не переводятся, кроме
//! правила языка ответов ([`crate::projects::language_rule`]).

use serde::{Deserialize, Serialize};

use crate::config::Env;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Ru,
    En,
}

impl Lang {
    /// `ru`, `ru_RU.UTF-8`, `ru-RU` → ru; другое непустое → en; пусто, `C`, `POSIX` → `None`.
    pub fn from_locale(s: &str) -> Option<Lang> {
        let s = s.trim();
        if s.is_empty() || s == "C" || s == "POSIX" || s.starts_with("C.") {
            return None;
        }
        Some(if s.to_ascii_lowercase().starts_with("ru") { Lang::Ru } else { Lang::En })
    }

    /// Значение настройки `ui.lang`: только `ru` или `en`.
    pub fn parse(s: &str) -> Option<Lang> {
        match s {
            "ru" => Some(Lang::Ru),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    /// Текст на этом языке.
    pub fn tr<'a>(self, ru: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::Ru => ru,
            Lang::En => en,
        }
    }

    pub fn is_en(self) -> bool {
        self == Lang::En
    }
}

/// Язык системы: `LC_ALL`, `LC_MESSAGES`, `LANG`, `LANGUAGE`; на macOS и Windows — язык системы,
/// если переменных нет (окно, запущенное из Finder или меню «Пуск», их не получает). Не определён — en.
pub fn system_lang(env: &dyn Env) -> Lang {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Some(l) = env.var(name).and_then(|v| Lang::from_locale(v.split(':').next().unwrap_or(""))) {
            return l;
        }
    }
    os_lang().unwrap_or(Lang::En)
}

#[cfg(target_os = "macos")]
fn os_lang() -> Option<Lang> {
    // `defaults read -g AppleLanguages` → `(\n    "ru-RU",\n    "en-US"\n)`.
    let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.split('"').nth(1)?;
    Lang::from_locale(first)
}

#[cfg(windows)]
fn os_lang() -> Option<Lang> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    // SAFETY: буфер на LOCALE_NAME_MAX_LENGTH (85) символов, длина передаётся.
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 1 {
        return None;
    }
    Lang::from_locale(&String::from_utf16_lossy(&buf[..(n - 1) as usize]))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_lang() -> Option<Lang> {
    None
}

/// Язык панели: `ui.lang` из настроек, иначе язык системы. В тестах сервера без настройки — ru
/// (тексты в тестах русские, а локаль машины, где они идут, бывает любой).
pub fn resolve(setting: Option<&str>, env: &dyn Env) -> Lang {
    if let Some(l) = setting.and_then(Lang::parse) {
        return l;
    }
    if cfg!(test) {
        return Lang::Ru;
    }
    system_lang(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Vars(Vec<(&'static str, &'static str)>);
    impl Env for Vars {
        fn var(&self, name: &str) -> Option<String> {
            self.0.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        }
        fn home(&self) -> std::path::PathBuf {
            "/".into()
        }
    }

    #[test]
    fn locale_picks_ru_or_en() {
        assert_eq!(Lang::from_locale("ru_RU.UTF-8"), Some(Lang::Ru));
        assert_eq!(Lang::from_locale("ru-RU"), Some(Lang::Ru));
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_locale("de_DE"), Some(Lang::En));
        assert_eq!(Lang::from_locale("C.UTF-8"), None);
        assert_eq!(Lang::from_locale(""), None);
    }

    #[test]
    fn env_order_and_setting_wins() {
        assert_eq!(system_lang(&Vars(vec![("LANG", "ru_RU.UTF-8")])), Lang::Ru);
        assert_eq!(system_lang(&Vars(vec![("LC_ALL", "en_US.UTF-8"), ("LANG", "ru_RU.UTF-8")])), Lang::En);
        assert_eq!(system_lang(&Vars(vec![("LC_ALL", "C"), ("LANG", "ru_RU.UTF-8")])), Lang::Ru);
        assert_eq!(resolve(Some("en"), &Vars(vec![("LANG", "ru_RU.UTF-8")])), Lang::En);
        assert_eq!(resolve(Some("ru"), &Vars(vec![("LANG", "en_US.UTF-8")])), Lang::Ru);
    }
}
