//! Известные красные тесты (`quality.knownRed`): тесты, что уже падают на базовой ветке. Проверка,
//! упавшая только на них, слияние не держит; новое падение — держит. Список — на репозиторий:
//! `{ "server": ["src/a.test.ts", "**/proxied-fetch*"] }` (массив — для всех репозиториев проекта).
//! Запись — файл теста (шаблон как в `onlyIf`) или имя теста cargo (`mod::test`, тоже шаблон).
//!
//! Упавшие тесты берутся из вывода vitest/jest (файлы) и cargo test (имена). Если их число не
//! сходится с итоговой строкой раннера (вывод обрезан, упала сборка) — разбор не засчитан, проверка
//! считается упавшей: лучше лишний возврат, чем пропущенное новое падение.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::config::glob_regex;

/// Список из настройки: свой у репозитория, иначе общий (`"*"` или массив).
pub fn list_for(v: &Value, repo: &str) -> Vec<String> {
    let pick = |x: &Value| x.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>());
    if v.is_array() {
        return pick(v).unwrap_or_default();
    }
    pick(&v[repo]).or_else(|| pick(&v["*"])).unwrap_or_default()
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("regex"))
}

fn strip_ansi(s: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\x1b\[[0-9;?]*[A-Za-z]").replace_all(s, "").into_owned()
}

/// Упавшие тесты по выводу; `None` — разобрать нельзя или число не сходится с итогом раннера.
pub fn failed_tests(output: &str) -> Option<Vec<String>> {
    static JS_FILE: OnceLock<Regex> = OnceLock::new();
    static JS_TOTAL: OnceLock<Regex> = OnceLock::new();
    static CARGO_TEST: OnceLock<Regex> = OnceLock::new();
    static CARGO_TOTAL: OnceLock<Regex> = OnceLock::new();
    let text = strip_ansi(output);
    let js_file = re(&JS_FILE, r"(?m)^\s*(?:FAIL|×|✗|❯)\s+(\S+\.(?:test|spec)\.[cm]?[jt]sx?)(?:\s|$)");
    let js_total = re(&JS_TOTAL, r"(?m)^\s*(?:Test Files|Test Suites:)\s+(\d+) failed");
    let cargo_test = re(&CARGO_TEST, r"(?m)^test (\S+) \.\.\. FAILED");
    let cargo_total = re(&CARGO_TOTAL, r"(?m)^test result: FAILED\. \d+ passed; (\d+) failed");
    let sum = |r: &Regex| r.captures_iter(&text).filter_map(|c| c[1].parse::<usize>().ok()).sum::<usize>();
    let (js_want, cargo_want) = (sum(js_total), sum(cargo_total));
    let files: BTreeSet<String> = js_file.captures_iter(&text).map(|c| c[1].to_string()).collect();
    let tests: BTreeSet<String> = cargo_test.captures_iter(&text).map(|c| c[1].to_string()).collect();
    if js_want + cargo_want == 0 || files.len() != js_want || tests.len() != cargo_want {
        return None;
    }
    Some(files.into_iter().chain(tests).collect())
}

/// Тест из списка известных красных: шаблон совпал с путём файла или именем теста.
pub fn is_known(test: &str, known: &[String]) -> bool {
    known.iter().any(|k| k == test || glob_regex(k).is_some_and(|r| r.is_match(test)))
}

/// Проверка упала только на известных красных: их список (для журнала); иначе `None`.
pub fn only_known(output: &str, known: &[String]) -> Option<Vec<String>> {
    if known.is_empty() {
        return None;
    }
    failed_tests(output).filter(|f| !f.is_empty() && f.iter().all(|t| is_known(t, known)))
}

/// Строка для сообщения задачи: тесты, красные на базе.
pub fn prompt_line(repo: &str, known: &[String]) -> Option<String> {
    (!known.is_empty()).then(|| {
        format!(
            "Known red on the base branch ({repo}): {} — the quality gate ignores them; do not fix or prove them unless the task is about them.",
            known.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VITEST: &str = "\x1b[31m FAIL \x1b[39m src/a/old.test.ts > suite > x\n ❯ src/b/proxied-fetch.test.ts (3 tests | 1 failed)\n ✓ src/ok.test.ts (2 tests)\n\n Test Files  2 failed | 40 passed (42)\n      Tests  2 failed | 300 passed\n";

    #[test]
    fn known_red_only_passes_new_failure_blocks() {
        let known = list_for(&serde_json::json!({ "server": ["src/a/old.test.ts", "**/proxied-fetch*"], "*": ["x"] }), "server");
        assert_eq!(failed_tests(VITEST).unwrap(), vec!["src/a/old.test.ts", "src/b/proxied-fetch.test.ts"]);
        assert!(only_known(VITEST, &known).is_some());
        let new = VITEST.replace("2 failed | 40", "3 failed | 39").replace(" ✓ src/ok.test.ts", " FAIL  src/new.test.ts > y\n ✓ src/ok.test.ts");
        assert!(only_known(&new, &known).is_none(), "новое падение держит слияние");
        let cut = VITEST.replace(" FAIL  src/a/old.test.ts > suite > x\n", "").replace("\x1b[31m FAIL \x1b[39m src/a/old.test.ts > suite > x\n", "");
        assert!(only_known(&cut, &known).is_none(), "упавших меньше, чем в итоге — не засчитано");
        assert!(only_known("error: could not compile", &known).is_none());
        assert_eq!(list_for(&serde_json::json!({ "*": ["x"] }), "admin"), vec!["x"]);
    }

    #[test]
    fn cargo_failures_by_name() {
        let out = "test a::b ... ok\ntest a::c ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n";
        assert!(only_known(out, &["a::c".into()]).is_some());
        assert!(only_known(out, &["a::b".into()]).is_none());
    }
}
