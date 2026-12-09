//! «Разрешать всегда» панели — по проектам, в `DATA_DIR/permissions.json` (формат `permission-rules.ts`).
//! Bash запоминается по частям команды («cd», «git status», «ls»): составная команда проходит без
//! вопроса, когда разрешены все её части. Опасные части не запоминаются никогда.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::shell::{self, words};
use crate::util::{read_json_or_default, write_json_pretty};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRules {
    /// Части команд Bash: «git status», «cd».
    #[serde(default)]
    pub bash: Vec<String>,
    /// Инструменты целиком: «Edit», «mcp__agtx__move_task».
    #[serde(default)]
    pub tools: Vec<String>,
}

type Store = BTreeMap<String, ProjectRules>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Bash,
    Tools,
}

/// Файл правил. Перед каждой правкой перечитывается: его может править и TS-панель, и человек.
pub struct PermissionRules {
    path: PathBuf,
    store: Mutex<Store>,
}

impl PermissionRules {
    pub fn new(path: PathBuf) -> Self {
        let store = read_json_or_default(&path);
        Self { path, store: Mutex::new(store) }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    fn rules_of(store: &Store, project_id: &str) -> ProjectRules {
        store.get(project_id).cloned().unwrap_or_default()
    }

    fn update(&self, f: impl FnOnce(&mut Store)) {
        let mut store = self.store.lock().unwrap();
        *store = read_json_or_default(&self.path);
        f(&mut store);
        if let Err(e) = write_json_pretty(&self.path, &*store) {
            tracing::warn!("не записать {}: {e:#}", self.path.display());
        }
    }

    /// Запомнить вызов; возвращает, что именно запомнено (пусто — нечего).
    pub fn remember(&self, project_id: &str, tool_name: &str, input: &Map<String, Value>) -> Vec<String> {
        let Some(preview) = remember_preview(tool_name, input) else { return Vec::new() };
        self.update(|store| {
            let mut rules = Self::rules_of(store, project_id);
            if tool_name == "Bash" {
                let set: BTreeSet<String> = rules.bash.iter().cloned().chain(preview.iter().cloned()).collect();
                rules.bash = set.into_iter().collect();
            } else {
                let set: BTreeSet<String> = rules.tools.iter().cloned().chain([tool_name.to_string()]).collect();
                rules.tools = set.into_iter().collect();
            }
            store.insert(project_id.to_string(), rules);
        });
        preview
    }

    /// Разрешён ли вызов правилами панели этого проекта.
    pub fn is_allowed(&self, project_id: &str, tool_name: &str, input: &Map<String, Value>) -> bool {
        let rules = Self::rules_of(&self.store.lock().unwrap(), project_id);
        if tool_name != "Bash" {
            return rules.tools.iter().any(|t| t == tool_name);
        }
        let check = analyze_bash(&command_of(input));
        check.blocked.is_empty() && !check.rememberable.is_empty() && check.rememberable.iter().all(|p| rules.bash.contains(p))
    }

    pub fn list(&self, project_id: &str) -> ProjectRules {
        Self::rules_of(&self.store.lock().unwrap(), project_id)
    }

    pub fn forget(&self, project_id: &str, kind: RuleKind, value: &str) {
        self.update(|store| {
            let mut rules = Self::rules_of(store, project_id);
            match kind {
                RuleKind::Bash => rules.bash.retain(|r| r != value),
                RuleKind::Tools => rules.tools.retain(|r| r != value),
            }
            store.insert(project_id.to_string(), rules);
        });
    }

    /// Разовая чистка файла от правил Bash, не похожих на команду ([`clean_bash_rules`]): по проекту (было, стало).
    pub fn clean_junk(&self) -> BTreeMap<String, (usize, usize)> {
        let dirs = agent_path_dirs();
        let mut out = BTreeMap::new();
        let mut store = self.store.lock().unwrap();
        *store = read_json_or_default(&self.path);
        let changed = clean_bash_rules(&mut store, &dirs);
        if !changed.is_empty() {
            if let Err(e) = write_json_pretty(&self.path, &*store) {
                tracing::warn!("не записать {}: {e:#}", self.path.display());
                return out;
            }
            out = changed;
        }
        out
    }

    /// Перечитать, если файл поправили руками.
    pub fn reload(&self) {
        *self.store.lock().unwrap() = read_json_or_default(&self.path);
    }
}

fn command_of(input: &Map<String, Value>) -> String {
    match input.get("command") {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

// ---------- разбор команды ----------

/// Команды, у которых важен подкоманд: «git status» и «git push» — разные правила.
const WITH_SUBCOMMAND: &[&str] =
    &["git", "gh", "yarn", "npm", "npx", "pnpm", "bun", "docker", "cargo", "kubectl", "glab", "systemctl", "agtx"];

/// Обёртки запускают другую команду: правило ставим на неё, а не на обёртку.
const WRAPPERS: &[&str] = &["env", "nice", "nohup", "time", "timeout", "stdbuf", "command"];

/// Слова оболочки перед командой части (`do rm x`, `if test …`, `! grep`): правило — на команду за ними.
const LEAD_KEYWORDS: &[&str] = &["do", "then", "else", "elif", "if", "while", "until", "!", "{"];

/// Части-конструкции без своей команды (`for x in …`, `done`, `esac`): правила с них нет.
const STRUCTURE_KEYWORDS: &[&str] = &["for", "case", "select", "done", "fi", "esac", "}", "in", "function", ";;"];

/// Встроенные команды оболочки: в `PATH` их нет, а правилом быть могут.
const BUILTINS: &[&str] = &["cd", "echo", "printf", "pwd", "test", "[", "true", "false", "type", "export", "set", "unset", "read", "wait", "jobs", "ulimit", "umask", "pushd", "popd", "dirs", "hash", "alias", "trap", "shift", "sleep", "setopt", "history", "fc", "builtin", "exit"];

/// Слова кода, совпадающие с программами (`import` — ImageMagick): из тел скриптов, не правила.
const CODE_WORDS: &[&str] = &["import", "from", "def", "class", "return", "print", "with", "try", "except", "assert", "await", "const", "let", "var"];

fn re(pattern: &'static str, cell: &'static OnceLock<Regex>) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("regex"))
}

/// Никогда не разрешаются навсегда: удаление, права, процессы, переписывание истории.
fn never() -> &'static [Regex] {
    static NEVER: OnceLock<Vec<Regex>> = OnceLock::new();
    NEVER.get_or_init(|| {
        [
            r"^rm\b",
            r"^rmdir\b",
            r"^sudo\b",
            r"^su\b",
            r"^dd\b",
            r"^mkfs",
            r"^chmod\b",
            r"^chown\b",
            r"^kill\b",
            r"^pkill\b",
            r"^killall\b",
            r"^shutdown\b",
            r"^reboot\b",
            r"^git (reset|clean|filter-branch|filter-repo|update-ref)\b",
            r"^git push\b.*(--force|\s-f\b)",
            r"^git branch -D\b",
            r"^(curl|wget)\b",
            r"^(sh|bash|zsh|eval|exec|source|\.)\b",
            r"^xargs\b",
            r"^sed\b.*\s-i",
            r"^find\b.*\s-(delete|exec|execdir|ok)\b",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("regex"))
        .collect()
    })
}

fn basename(p: &str) -> &str {
    let trimmed = p.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() { p } else { trimmed };
    trimmed.rsplit(|c| c == '/' || (cfg!(windows) && c == '\\')).next().unwrap_or(trimmed)
}

fn is_env_assignment(w: &str) -> bool {
    static ENV: OnceLock<Regex> = OnceLock::new();
    re(r"^[A-Za-z0-9_]+=", &ENV).is_match(w)
}

fn is_wrapper_arg(w: &str) -> bool {
    static NUM: OnceLock<Regex> = OnceLock::new();
    w.starts_with('-') || re(r"^[0-9]+[smhd]?$", &NUM).is_match(w)
}

/// «git -C path log --oneline» → «git log»; «FOO=1 yarn test» → «yarn test»; «cd /x» → «cd».
fn prefix_of(segment: &str) -> Option<String> {
    let mut w: std::collections::VecDeque<String> = words(segment).into();
    // Переменные окружения и обёртки с их флагами/аргументами («timeout 30», «env -i») пропускаем.
    if w.front().is_some_and(|x| STRUCTURE_KEYWORDS.contains(&x.as_str())) {
        return None;
    }
    loop {
        while w.front().is_some_and(|x| is_env_assignment(x) || LEAD_KEYWORDS.contains(&x.as_str())) {
            w.pop_front();
        }
        match w.front() {
            Some(first) if WRAPPERS.contains(&basename(first)) => {}
            _ => break,
        }
        if w.len() == 1 {
            break; // «env» сам по себе — печать окружения
        }
        w.pop_front();
        while w.front().is_some_and(|x| is_wrapper_arg(x)) {
            w.pop_front();
        }
    }
    let first = w.front()?;
    let unquoted = first.trim_start_matches(['"', '\'']).trim_end_matches(['"', '\'']);
    let cmd = basename(unquoted).to_string();
    if !WITH_SUBCOMMAND.contains(&cmd.as_str()) {
        return Some(cmd);
    }
    // Подкоманда — первое слово не-флаг; у git пропускаем -C <путь> и -c <ключ=знач>.
    let mut i = 1;
    while i < w.len() {
        if (w[i] == "-C" || w[i] == "-c") && cmd == "git" {
            i += 2;
            continue;
        }
        if w[i].starts_with('-') {
            i += 1;
            continue;
        }
        return Some(format!("{cmd} {}", w[i]));
    }
    Some(cmd)
}

/// Запись в файл перенаправлением (кроме /dev/null и 2>&1), подстановки команд (`$(…)`, `` `…` ``,
/// `<(…)`, `>(…)`) — такое не запоминаем.
fn unsafe_shape(command: &str) -> bool {
    static SINGLE: OnceLock<Regex> = OnceLock::new();
    static DOUBLE: OnceLock<Regex> = OnceLock::new();
    static REDIRECT: OnceLock<Regex> = OnceLock::new();
    static DEVNULL: OnceLock<Regex> = OnceLock::new();
    static DUP: OnceLock<Regex> = OnceLock::new();
    // В одинарных кавычках shell ничего не подставляет и не перенаправляет; в двойных — только $( ) и ` `.
    if shell::has_substitution(command) {
        return true;
    }
    let bare = re(r"'[^']*'", &SINGLE).replace_all(command, "''");
    let no_double = re(r#""[^"]*""#, &DOUBLE).replace_all(&bare, "\"\"");
    re(r"[0-9]?>>?\s*[^\s&|;]+", &REDIRECT).find_iter(&no_double).any(|m| {
        let r = m.as_str();
        !re(r">\s*/dev/null$", &DEVNULL).is_match(r) && !re(r">&[0-9]$", &DUP).is_match(r)
    })
}

/// Сегмент без переменных окружения и обёрток: «timeout 5 rm -rf x» → «rm -rf x».
pub(crate) fn strip_wrappers(segment: &str) -> String {
    let mut w: std::collections::VecDeque<String> = words(segment).into();
    loop {
        while w.front().is_some_and(|x| is_env_assignment(x) || LEAD_KEYWORDS.contains(&x.as_str())) {
            w.pop_front();
        }
        if w.len() < 2 || !WRAPPERS.contains(&basename(&w[0])) {
            break;
        }
        w.pop_front();
        while w.front().is_some_and(|x| is_wrapper_arg(x)) {
            w.pop_front();
        }
    }
    Vec::from(w).join(" ")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BashRuleCheck {
    /// Части, которые можно запомнить.
    pub rememberable: Vec<String>,
    /// Части, которые не запоминаются никогда (команда с ними будет спрашивать всегда).
    pub blocked: Vec<String>,
}

fn push_unique(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

/// Here-doc не запоминается: тело — то текст, то команды, и правилом его не покрыть.
const HEREDOC: &str = "here-doc";

pub fn analyze_bash(command: &str) -> BashRuleCheck {
    let mut out = BashRuleCheck::default();
    let shape_unsafe = unsafe_shape(command);
    for seg in shell::segments(command) {
        let Some(prefix) = prefix_of(&seg) else { continue };
        let core = strip_wrappers(&seg);
        if never().iter().any(|r| r.is_match(&core)) {
            push_unique(&mut out.blocked, prefix);
        } else {
            push_unique(&mut out.rememberable, prefix);
        }
    }
    if shape_unsafe {
        push_unique(&mut out.blocked, "запись в файл или подстановка команды".to_string());
    }
    if shell::strip_heredocs(command).heredoc {
        push_unique(&mut out.blocked, HEREDOC.to_string());
    }
    out
}

/// Части команды без переменных окружения и обёрток («timeout 5 cargo test -p x» → «cargo test -p x»),
/// слова через один пробел; `None` — запись в файл, подстановка команды или here-doc (правилом такое
/// не покрыть).
pub fn command_parts(command: &str) -> Option<Vec<String>> {
    if unsafe_shape(command) || shell::strip_heredocs(command).heredoc {
        return None;
    }
    Some(shell::segments(command).iter().map(|s| words(&strip_wrappers(s)).join(" ")).filter(|s| !s.is_empty()).collect())
}

/// Префикс правила для части команды: «git -C x log --oneline» → «git log», «ls -la» → «ls».
pub fn command_prefix(part: &str) -> Option<String> {
    prefix_of(part)
}

/// Часть команды, которую «Разрешать всегда» не запоминает никогда (rm, sudo, curl, force-push…).
pub fn never_remembered(part: &str) -> bool {
    never().iter().any(|r| r.is_match(part))
}

/// Правило Bash похоже на команду: голова — имя программы из `PATH` агента или встроенная команда
/// оболочки, без кода и знаков (`try:`, `{`, `open(f,'w')`, `''` из тел скриптов — нет).
pub fn plausible_rule(rule: &str, path_dirs: &[String]) -> bool {
    static HEAD: OnceLock<Regex> = OnceLock::new();
    static SUB: OnceLock<Regex> = OnceLock::new();
    let mut w = rule.split(' ');
    let Some(head) = w.next() else { return false };
    let sub_ok = w.all(|x| re(r"^[A-Za-z0-9_][A-Za-z0-9_.:+-]*$", &SUB).is_match(x));
    let head_ok = re(r"^[A-Za-z0-9_][A-Za-z0-9_.+-]*$", &HEAD).is_match(head) && !LEAD_KEYWORDS.contains(&head) && !STRUCTURE_KEYWORDS.contains(&head) && !CODE_WORDS.contains(&head);
    sub_ok && head_ok && (BUILTINS.contains(&head) || crate::shell_env::which_in(head, path_dirs).is_some())
}

/// Папки поиска программ агента: `PATH` входной оболочки (если уже прочитан), панели, обычные места.
pub fn agent_path_dirs() -> Vec<String> {
    let login = crate::shell_env::login().get(false);
    let current = std::env::var("PATH").ok();
    crate::shell_env::search_path(login.get("PATH").map(String::as_str), current.as_deref(), &dirs::home_dir().unwrap_or_default())
}

/// Убрать из правил Bash всё, что не похоже на команду (обрывки тел here-doc и скриптов из прежних
/// версий): по проекту — (было, стало).
pub fn clean_bash_rules(store: &mut BTreeMap<String, ProjectRules>, path_dirs: &[String]) -> BTreeMap<String, (usize, usize)> {
    let mut out = BTreeMap::new();
    for (pid, rules) in store.iter_mut() {
        let before = rules.bash.len();
        rules.bash.retain(|r| plausible_rule(r, path_dirs));
        if rules.bash.len() != before {
            out.insert(pid.clone(), (before, rules.bash.len()));
        }
    }
    out
}

/// Что запомнит «Разрешать всегда» для этого вызова; `None` — запомнить нечего.
pub fn remember_preview(tool_name: &str, input: &Map<String, Value>) -> Option<Vec<String>> {
    if tool_name == "Bash" {
        let check = analyze_bash(&command_of(input));
        let dirs = agent_path_dirs();
        // Хоть одна часть не похожа на команду — разбор ошибся (тело скрипта): не запоминаем ничего.
        let ok = !check.rememberable.is_empty() && check.blocked.is_empty() && check.rememberable.iter().all(|r| plausible_rule(r, &dirs));
        return ok.then_some(check.rememberable);
    }
    // Вопросы и план — не разрешения.
    if tool_name == "AskUserQuestion" || tool_name == "ExitPlanMode" {
        return None;
    }
    Some(vec![tool_name.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(cmd: &str) -> Map<String, Value> {
        json!({ "command": cmd }).as_object().unwrap().clone()
    }

    #[test]
    fn prefixes() {
        let c = analyze_bash("cd /x && git -C path log --oneline | head -5; FOO=1 yarn test");
        assert_eq!(c.rememberable, vec!["cd", "git log", "head", "yarn test"]);
        assert!(c.blocked.is_empty());
        assert_eq!(analyze_bash("timeout 30 cargo test -p x").rememberable, vec!["cargo test"]);
        assert_eq!(analyze_bash("env").rememberable, vec!["env"]);
        assert_eq!(analyze_bash("/usr/bin/git status").rememberable, vec!["git status"]);
        assert_eq!(analyze_bash("echo 'a && b'").rememberable, vec!["echo"]);
    }

    #[test]
    fn blocked() {
        assert_eq!(analyze_bash("timeout 5 rm -rf x").blocked, vec!["rm"]);
        assert_eq!(analyze_bash("git push --force").blocked, vec!["git push"]);
        assert!(analyze_bash("git push origin main").blocked.is_empty());
        assert_eq!(analyze_bash("echo hi > out.txt").blocked, vec!["запись в файл или подстановка команды"]);
        assert!(analyze_bash("make 2>&1 > /dev/null").blocked.is_empty());
        assert!(!analyze_bash("echo $(whoami)").blocked.is_empty());
        assert!(analyze_bash("echo '$(whoami)'").blocked.is_empty());
        assert_eq!(analyze_bash("sed -i s/a/b/ f").blocked, vec!["sed"]);
        assert_eq!(analyze_bash("diff <(ls a) b").blocked, vec!["запись в файл или подстановка команды"]);
        assert_eq!(analyze_bash("python3 - <<'EOF'\nprint(1)\nEOF").blocked, vec![HEREDOC]);
        assert_eq!(command_parts("python3 - <<'EOF'\nprint(1)\nEOF"), None);
        // `&` и `( … )` делят команду; части из обоих прочтений.
        assert_eq!(analyze_bash("sleep 1 & ls").rememberable, vec!["sleep", "ls"]);
        assert_eq!(command_parts("(cd x && make)"), Some(vec!["(cd x".into(), "make)".into(), "cd x".into(), "make".into()]));
    }

    #[test]
    fn preview() {
        assert_eq!(remember_preview("Bash", &input("git status && ls")), Some(vec!["git status".into(), "ls".into()]));
        assert_eq!(remember_preview("Bash", &input("rm x")), None);
        assert_eq!(remember_preview("AskUserQuestion", &Map::new()), None);
        assert_eq!(remember_preview("Edit", &Map::new()), Some(vec!["Edit".into()]));
    }

    #[test]
    fn rules_only_from_command_heads() {
        // `do rm x` — команда `rm`, а не правило «do».
        assert_eq!(analyze_bash("for f in a b; do rm $f; done").blocked, vec!["rm"]);
        assert_eq!(analyze_bash("if test -f a; then cat a; fi").rememberable, vec!["test", "cat"]);
        // Многострочный скрипт без here-doc: обрывки кода правилами не становятся.
        assert_eq!(remember_preview("Bash", &input("python3 -c 'x=1'\ntry:\n  open(f,'w').write(s)\nelse:\n  {")), None);
        let dirs = agent_path_dirs();
        for junk in ["try:", "else:", "{", "''", "open(f,'w').write(s)", "(\"\"\"<<<<<<<", "EOF", "old_a", "do", "agtx </dev/null", ""] {
            assert!(!plausible_rule(junk, &dirs), "{junk}");
        }
        for ok in ["cd", "git status", "ls", "sleep", "cargo test"] {
            assert!(plausible_rule(ok, &dirs), "{ok}");
        }
        let mut store: Store = [("p".to_string(), ProjectRules { bash: vec!["ls".into(), "try:".into(), "{".into()], tools: vec!["Edit".into()] })].into();
        assert_eq!(clean_bash_rules(&mut store, &dirs), [("p".to_string(), (3, 1))].into());
        assert_eq!(store["p"].bash, vec!["ls"]);
    }

    #[test]
    fn store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("permissions.json");
        let rules = PermissionRules::new(path.clone());
        assert!(!rules.is_allowed("p", "Bash", &input("git status && ls")));
        assert_eq!(rules.remember("p", "Bash", &input("git status && ls")), vec!["git status", "ls"]);
        assert!(rules.is_allowed("p", "Bash", &input("ls -la; git status")));
        assert!(!rules.is_allowed("p", "Bash", &input("ls && git push")));
        assert!(!rules.is_allowed("other", "Bash", &input("ls")));
        rules.remember("p", "Edit", &Map::new());
        assert!(rules.is_allowed("p", "Edit", &Map::new()));
        // Формат файла — как у permission-rules.ts.
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw, json!({ "p": { "bash": ["git status", "ls"], "tools": ["Edit"] } }));
        rules.forget("p", RuleKind::Bash, "ls");
        assert_eq!(rules.list("p").bash, vec!["git status"]);
        // Чужая правка файла не теряется при следующей записи.
        std::fs::write(&path, r#"{"q":{"bash":["make"],"tools":[]},"p":{"bash":["git status"],"tools":["Edit"]}}"#).unwrap();
        rules.remember("p", "Write", &Map::new());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["q"]["bash"], json!(["make"]));
    }
}
