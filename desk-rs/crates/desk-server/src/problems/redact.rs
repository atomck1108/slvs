//! Очистка текста отчёта о проблеме от личных данных до того, как его увидит владелец.
//!
//! Порядок: учётные данные в URL → токены и ключи → e-mail → пути проектов → домашняя папка (`~`) →
//! папки задач (`worktrees/…`) → названия проектов, репозиториев и хостов → имя пользователя.
//! Что заменить, кроме общих шаблонов, знает [`Redactor`]: его собирает [`Redactor::from_desk`].

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

/// Метка вместо пути или названия проекта.
pub const PROJECT: &str = "<project>";
pub const USER: &str = "<user>";
pub const EMAIL: &str = "<email>";

/// Названия короче — не заменяются (слишком часто совпадают с обычными словами).
const MIN_NAME: usize = 3;
/// Общие слова и имя самой программы: проект может так называться, но это не личное.
const COMMON: &[&str] = &["main", "app", "web", "src", "test", "tests", "default", "home", "user", "users", "project", "projects", "repo", "repos", "slvs", "s.l.v.s.", "claude", "desk", "docs", "root"];

static URL_CREDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z][A-Za-z0-9+.\-]*://)[^\s/@:]+:[^\s/@]+@").unwrap());

/// Токены: (шаблон, замена). Префикс оставлен — видно, что был за ключ. `ключ=значение` — первым:
/// `Authorization: Bearer …` уходит целиком.
static TOKENS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        // `key=…`, `"token": "…"`, `password: …`, `?access_token=…`.
        (
            r#"(?i)\b((?:api[_\-]?key|x-api-key|access[_\-]?token|refresh[_\-]?token|auth[_\-]?token|token|secret|client[_\-]?secret|password|passwd|pwd|authorization)["']?\s*[:=]\s*["']?)(?:Bearer\s+)?[^\s"',;&<>]{4,}"#,
            "${1}***",
        ),
        (r"(?i)\bBearer\s+[A-Za-z0-9._~+/=\-]{6,}", "Bearer ***"),
        (r"\bsk-[A-Za-z0-9_\-]{12,}", "sk-***"),
        (r"\b(gh[pousr])_[A-Za-z0-9]{16,}", "${1}_***"),
        (r"\bgithub_pat_[A-Za-z0-9_]{16,}", "github_pat_***"),
        (r"\bglpat-[A-Za-z0-9_\-]{12,}", "glpat-***"),
        (r"\bxox[abprs]-[A-Za-z0-9\-]{10,}", "xox*-***"),
        (r"\bAKIA[0-9A-Z]{16}\b", "AKIA***"),
        (r"\bAIza[0-9A-Za-z_\-]{30,}", "AIza***"),
        // Токен бота Telegram: `123456789:AA…`.
        (r"\b\d{6,12}:[A-Za-z0-9_\-]{30,}", "<bot-token>"),
    ]
    .into_iter()
    .map(|(re, to)| (Regex::new(re).unwrap(), to))
    .collect()
});

static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}").unwrap());

/// Папка задачи: `worktrees/<проект>/<репозиторий>/<задача>` — в названии задачи её смысл.
static WORKTREE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(worktrees[/\\]+)[^/\\\s]+(?:[/\\]+[^/\\\s]+){0,2}").unwrap());

/// Что вычистить, кроме общих шаблонов.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Домашняя папка → `~`.
    pub home: Option<String>,
    /// Имена пользователя (из домашней папки, `USER`, `USERNAME`).
    pub users: Vec<String>,
    /// Пути проектов, корня репозиториев, волта → [`PROJECT`].
    pub paths: Vec<String>,
    /// Названия и id проектов, репозиториев, хосты Redmine → [`PROJECT`].
    pub names: Vec<String>,
}

/// Варианты записи пути: как есть, с `\` (Windows) и с `\\` (Windows в JSON).
fn path_forms(p: &str) -> Vec<String> {
    let p = p.trim_end_matches(['/', '\\']);
    if p.len() < 2 {
        return vec![];
    }
    let back = p.replace('/', "\\");
    let mut v = vec![p.to_string(), p.replace('\\', "/"), back.clone(), back.replace('\\', "\\\\")];
    v.sort();
    v.dedup();
    v
}

/// Одно регулярное выражение на все слова: целым словом, без учёта регистра. `\b` — только с той
/// стороны, где слово начинается или кончается буквой (у «S.L.V.S.» его нет).
fn words_regex(words: &[String]) -> Option<Regex> {
    let mut ws: Vec<&String> = words.iter().filter(|w| w.chars().count() >= MIN_NAME && !COMMON.contains(&w.to_lowercase().as_str())).collect();
    if ws.is_empty() {
        return None;
    }
    // Длинные первыми: «my-app-server» раньше «my-app».
    ws.sort_by_key(|w| std::cmp::Reverse(w.len()));
    ws.dedup();
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let alts: Vec<String> = ws
        .iter()
        .map(|w| {
            let l = if word(w.chars().next()) { r"\b" } else { "" };
            let r = if word(w.chars().last()) { r"\b" } else { "" };
            format!("{l}{}{r}", regex::escape(w))
        })
        .collect();
    RegexBuilder::new(&alts.join("|")).case_insensitive(true).build().ok()
}

impl Redactor {
    pub fn redact(&self, text: &str) -> String {
        let mut s = URL_CREDS.replace_all(text, "${1}***@").into_owned();
        for (re, to) in TOKENS.iter() {
            s = re.replace_all(&s, *to).into_owned();
        }
        s = EMAIL_RE.replace_all(&s, EMAIL).into_owned();
        // Пути: длинные первыми, чтобы папка проекта в домашней заменилась целиком.
        let mut paths: Vec<(String, &str)> = self.paths.iter().flat_map(|p| path_forms(p)).map(|p| (p, PROJECT)).collect();
        if let Some(h) = &self.home {
            paths.extend(path_forms(h).into_iter().map(|p| (p, "~")));
        }
        paths.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        for (p, to) in &paths {
            s = s.replace(p.as_str(), to);
        }
        s = WORKTREE.replace_all(&s, "${1}<task>").into_owned();
        if let Some(re) = words_regex(&self.names) {
            s = re.replace_all(&s, PROJECT).into_owned();
        }
        if let Some(re) = words_regex(&self.users) {
            s = re.replace_all(&s, USER).into_owned();
        }
        s
    }

    /// Все строки JSON (ключи не трогаются).
    pub fn redact_json(&self, v: &mut serde_json::Value) {
        match v {
            serde_json::Value::String(s) => *s = self.redact(s),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| self.redact_json(x)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| self.redact_json(x)),
            _ => {}
        }
    }

    /// Из окружения и конфига панели: дом, пользователь, проекты, репозитории, волт, Redmine.
    pub fn from_desk(desk: &crate::Desk) -> Redactor {
        let home = desk.env.home();
        let mut users: Vec<String> = ["USER", "USERNAME", "LOGNAME"].iter().filter_map(|k| desk.env.var(k)).collect();
        users.extend(home.file_name().map(|n| n.to_string_lossy().into_owned()));
        let c = desk.config();
        let mut paths = vec![c.repos_root.clone(), c.vault_path.clone()];
        paths.extend(c.harness_path.clone());
        paths.push(c.claude.cwd.clone());
        paths.extend(c.claude.additional_directories.iter().cloned());
        let mut names = vec![desk.obsidian.vault_name.clone()];
        let mut hosts = vec![c.redmine_url.clone()];
        for p in std::iter::once(&c.main_project).chain(c.projects.iter()) {
            names.push(p.id.clone());
            names.push(p.name.clone());
            names.extend(p.repos.iter().cloned());
            paths.extend(p.repos_root.clone());
            for r in &p.repo_list {
                names.push(r.name.clone());
                paths.push(r.path.clone());
            }
            if let Some(gh) = &p.github {
                names.push(gh.clone());
                names.extend(gh.split('/').map(str::to_string));
            }
            hosts.extend(p.redmine_url.clone());
        }
        names.extend(desk.git.list_repo_names().unwrap_or_default());
        names.extend(hosts.iter().filter_map(|u| url::Url::parse(u).ok()?.host_str().map(str::to_string)));
        // Путь без папки (`/`, `.`) не путь проекта.
        paths.retain(|p| p.trim_matches(['/', '\\', '.']).len() > 1 && std::path::Path::new(p) != home);
        names.retain(|n| !n.trim().is_empty());
        Redactor { home: Some(home.to_string_lossy().into_owned()).filter(|h| h.len() > 1), users, paths, names }
    }
}
