use std::borrow::Cow;

use super::*;

static KEY_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b([A-Z0-9_\-]*(?:token|secret|passw(?:or)?d|passwd|api[_\-]?key|apikey|auth|credential|private[_\-]?key)[A-Z0-9_\-]*)(\s*[=:]\s*|\s+)("[^"]*"|'[^']*'|[^\s"'&;|]+)"#).unwrap()
});
static BEARER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/\-]{8,}=*").unwrap());
static URL_PASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(://[^/\s:@]+):[^@\s/]+@").unwrap());
static BOT_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{6,12}:[A-Za-z0-9_\-]{30,}\b").unwrap());
/// Похоже на ключ: известные префиксы или длинная строка из букв и цифр вперемешку.
static KEYLIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:sk|pk|rk|ghp|gho|ghs|ghu|github_pat|glpat|xox[abprs]|AKIA|AIza|ya29)[A-Za-z0-9_\-]{12,}|\b[A-Za-z0-9_\-+/]{32,}={0,2}").unwrap()
});

/// Скрыть секреты в тексте: известные значения и всё, что похоже на токен или ключ.
pub fn mask(text: &str, known: &[&str]) -> String {
    // Переписываем строку, только если регэксп что-то нашёл: чаще всего секретов в тексте нет.
    fn apply(s: &mut String, re: &Regex, rep: &str) {
        if let Cow::Owned(done) = re.replace_all(s, rep) {
            *s = done;
        }
    }
    let mut s = text.to_string();
    for k in known.iter().filter(|k| k.len() >= 6) {
        if s.contains(*k) {
            s = s.replace(*k, "•••");
        }
    }
    apply(&mut s, &BOT_TOKEN, "•••");
    apply(&mut s, &URL_PASS, "$1:•••@");
    apply(&mut s, &BEARER, "$1 •••");
    apply(&mut s, &KEY_VALUE, "$1$2•••");
    let keylike = |c: &regex::Captures| {
        let m = &c[0];
        // Пути и обычные слова не трогаем: у ключа есть и буквы, и цифры, и нет «/» в начале.
        let digits = m.chars().filter(char::is_ascii_digit).count();
        let letters = m.chars().filter(char::is_ascii_alphabetic).count();
        if m.contains('/') && !m.ends_with('=') || digits < 4 || letters < 4 {
            m.to_string()
        } else {
            "•••".to_string()
        }
    };
    if let Cow::Owned(done) = KEYLIKE.replace_all(&s, keylike) {
        s = done;
    }
    s
}
