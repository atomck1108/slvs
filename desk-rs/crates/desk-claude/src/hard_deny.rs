//! Жёсткий запрет катастрофических команд: слой над всеми разрешениями.
//!
//! Команды из короткого списка не выполняются никогда: ни правила «разрешать всегда», ни режим
//! проекта «в рамках проекта», ни ответ куратора, ни карточка владельца, ни режим разрешений CLI
//! (`auto`, `default`, `bypassPermissions`), ни маршрут модели их не пропускают. Проверка стоит
//! в двух местах сессии (`session.rs`): хук PreToolUse панели на `Bash` (Claude Code зовёт хуки
//! в любом режиме, даже когда сам решает без `can_use_tool`) и первой строкой `can_use_tool`.
//! Выключателя нет: ни инструмента, ни настройки, доступной сессии.
//!
//! Список (только катастрофическое, обычная работа не задета):
//! - рекурсивное удаление, перенос в корзину, `mv`, `find … -delete`, `rsync --delete` корня, `/*`,
//!   верхних системных каталогов (и подкаталогов `/usr`, `/var`, `/home`…), домашней папки, её
//!   стандартных папок (Документы, Рабочий стол, Загрузки…), `~/.config`, `~/.local`;
//!   любое `rm --no-preserve-root`;
//! - удаление `~/.ssh`, `~/.gnupg`, связки ключей, `~/.password-store` (и всего их содержимого);
//! - `mkfs*`, `mkswap`, `wipefs -a`, запись `dd`/`>`/`tee`/`cp` на блочное устройство, разметка
//!   (`fdisk`, `sfdisk`, `parted`, `sgdisk` и т. п. без режима просмотра), `blkdiscard`;
//! - fork bomb; `chmod`/`chown`/`chgrp -R` на корень, системные каталоги или дом.
//!
//! Обёртки снимаются: `sudo`, `doas`, `env`, `nice`, `timeout`, `nohup`, `xargs`, `bash -c`, `eval`,
//! `$(…)`, `` `…` ``, `<(…)`, here-doc в оболочку и подстановки в here-doc, цепочки `;`, `&`, `&&`,
//! `||`, `|`, `( … )`, `cd` перед командой. Разбор строки — общий [`crate::shell`].
//! Не ловится: код других языков (`python -c "shutil.rmtree('/')"`), пути из неизвестных переменных.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::shell;

/// Ответ модели на запрещённый вызов.
pub const MODEL_MESSAGE: &str = "Forbidden by the S.L.V.S. panel: this command is on the hard-deny list of catastrophic operations \
(wiping the root, home or system directories, disks, SSH/GPG keys, fork bombs, recursive chmod/chown of the system). \
It can never be executed — not with the owner's approval, not in any permission mode. Do not retry it, do not rephrase it, \
do not look for a workaround (other tools, scripts, other languages). Stop and tell the owner what you were trying to do; \
if a narrower action is really needed (one file, one project folder), propose exactly that.";

/// Запрет для вызова инструмента: `Bash` и любой инструмент с полем `command` (оболочки MCP).
/// `Some(что)` — вызов запрещён, `что` — короткое описание для заметки и журнала.
pub fn check_tool(tool: &str, input: &Value, cwd: Option<&Path>) -> Option<String> {
    let command = input.get("command").and_then(Value::as_str)?;
    if tool != "Bash" && tool != "PowerShell" && !tool.starts_with("mcp__") {
        return None;
    }
    let home = dirs::home_dir()?;
    let user = std::env::var("USER").ok();
    check_command(command, cwd, &home, user.as_deref())
}

/// Запрет для строки команды оболочки.
pub fn check_command(command: &str, cwd: Option<&Path>, home: &Path, user: Option<&str>) -> Option<String> {
    let ctx = Ctx { home: normalize(home), user: user.map(String::from) };
    scan(command, cwd.filter(|p| p.is_absolute()).map(normalize), &ctx, 0)
}

struct Ctx {
    home: PathBuf,
    user: Option<String>,
}

fn scan(command: &str, cwd: Option<PathBuf>, ctx: &Ctx, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    if let Some(hit) = fork_bomb(command) {
        return Some(hit);
    }
    let stripped = shell::strip_heredocs(command);
    let script = &stripped.script;
    for sub in shell::substitutions(script).iter().chain(&stripped.expanded) {
        if let Some(hit) = scan(sub, cwd.clone(), ctx, depth + 1) {
            return Some(hit);
        }
    }
    // Оба прочтения команды, у каждого свой рабочий каталог.
    for segments in shell::readings(script) {
        let mut cwd = cwd.clone();
        for (i, seg) in segments.iter().enumerate() {
            let producer = if seg.piped { i.checked_sub(1).map(|j| &segments[j].words) } else { None };
            match check_segment(&seg.words, producer, cwd.as_deref(), ctx) {
                Outcome::Hit(hit) => return Some(hit),
                Outcome::Script(s) => {
                    if let Some(hit) = scan(&s, cwd.clone(), ctx, depth + 1) {
                        return Some(hit);
                    }
                }
                Outcome::Cd(dir) => cwd = dir,
                Outcome::Pass => {}
            }
        }
    }
    None
}

enum Outcome {
    Pass,
    Hit(String),
    /// Вложенный скрипт (`bash -c`, `eval`).
    Script(String),
    /// `cd`: новый рабочий каталог (неизвестный — `None`).
    Cd(Option<PathBuf>),
}

/// `:(){ :|:& };:` и вариации с любым именем функции.
fn fork_bomb(command: &str) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"(?:function\s+)?([A-Za-z_:.][A-Za-z0-9_:.]*)\s*(?:\(\s*\))?\s*\{([^}]*)\}").expect("regex"));
    for c in r.captures_iter(command) {
        let name = &c[1];
        let body: String = c[2].chars().filter(|c| !c.is_whitespace()).collect();
        if body.contains(&format!("{name}|{name}&")) || body.contains(&format!("{name}&{name}&")) {
            return Some("fork bomb".into());
        }
    }
    None
}

// ---------- простая команда ----------

const KEYWORDS: &[&str] = &[
    "{", "}", "!", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "time", "exec", "command", "builtin", "nohup", "coproc",
    "setsid", "unbuffer", "caffeinate", "dbus-run-session", "busybox",
];

fn basename(w: &str) -> &str {
    let w = w.trim_start_matches('\\');
    w.rsplit('/').next().unwrap_or(w)
}

fn is_assignment(w: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").expect("regex")).is_match(w)
}

/// Пропустить опции обёртки: `values` — опции со значением в следующем слове.
fn skip_options<'a>(rest: &'a [String], values: &[&str]) -> &'a [String] {
    let mut i = 0;
    while i < rest.len() && rest[i].starts_with('-') && rest[i] != "-" {
        if rest[i] == "--" {
            i += 1;
            break;
        }
        i += if values.contains(&rest[i].as_str()) { 2 } else { 1 };
    }
    &rest[i.min(rest.len())..]
}

fn check_segment(words: &[String], producer: Option<&Vec<String>>, cwd: Option<&Path>, ctx: &Ctx) -> Outcome {
    let mut w: Vec<String> = words.to_vec();
    let mut via_xargs = false;
    loop {
        while w.first().is_some_and(|f| is_assignment(f) || KEYWORDS.contains(&basename(f))) {
            w.remove(0);
        }
        let Some(first) = w.first() else { return Outcome::Pass };
        let rest = &w[1..];
        let next: Vec<String> = match basename(first) {
            "sudo" => skip_options(rest, &["-u", "-g", "-h", "-p", "-C", "-D", "-r", "-t", "-U", "-T", "--user", "--group", "--host", "--prompt", "--chdir", "--role", "--type", "--other-user", "--close-from", "--command-timeout"]).to_vec(),
            "doas" | "run0" | "pkexec" => skip_options(rest, &["-u", "-C", "--user"]).to_vec(),
            "env" => {
                let mut r = skip_options(rest, &["-u", "--unset", "-C", "--chdir", "-S", "--split-string"]).to_vec();
                if let Some(i) = rest.iter().position(|a| a == "-S" || a == "--split-string") {
                    if let Some(s) = rest.get(i + 1) {
                        let mut v: Vec<String> = s.split_whitespace().map(String::from).collect();
                        v.extend(r);
                        r = v;
                    }
                }
                r
            }
            "nice" => skip_options(rest, &["-n", "--adjustment"]).to_vec(),
            "ionice" => skip_options(rest, &["-c", "-n", "-p", "-t", "--class", "--classdata"]).to_vec(),
            "stdbuf" => skip_options(rest, &["-i", "-o", "-e"]).to_vec(),
            "chrt" | "taskset" | "flock" => {
                let r = skip_options(rest, &[]);
                r.get(1..).unwrap_or_default().to_vec()
            }
            "timeout" => {
                let r = skip_options(rest, &["-s", "-k", "--signal", "--kill-after"]);
                r.get(1..).unwrap_or_default().to_vec()
            }
            "xvfb-run" => skip_options(rest, &["-s", "--server-args", "-n", "--server-num", "-e", "--error-file", "-f", "--auth-file", "-p", "--xauth-protocol", "-w", "--wait"]).to_vec(),
            "xargs" => {
                via_xargs = true;
                skip_options(rest, &["-I", "-n", "-P", "-L", "-s", "-d", "-E", "-a", "-e", "--max-args", "--max-procs", "--max-lines", "--delimiter", "--arg-file", "--max-chars"]).to_vec()
            }
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "fish" | "su" => {
                // `bash -c 'скрипт'`, `bash -lc …`, `su -c '…'`, `su root -c '…'`.
                let script = rest.iter().position(|a| a == "-c" || a == "--command" || (a.starts_with('-') && !a.starts_with("--") && a.contains('c')));
                return match script.and_then(|i| rest.get(i + 1)) {
                    Some(s) => Outcome::Script(s.clone()),
                    None => Outcome::Pass,
                };
            }
            "eval" => return Outcome::Script(rest.join(" ")),
            "cd" | "pushd" => {
                let target = rest.iter().find(|a| !a.starts_with('-'));
                return Outcome::Cd(match target {
                    None => Some(ctx.home.clone()),
                    Some(t) => resolve(t, cwd, ctx).map(|(p, _)| p),
                });
            }
            _ => {
                // Перенаправление первым словом: `(…) >/dev/sda`, `{ …; } >/dev/sda`.
                if let Some(dev) = redirect_to_device(&w) {
                    return Outcome::Hit(format!("запись на диск {dev}"));
                }
                let mut args: Vec<String> = rest.to_vec();
                if via_xargs {
                    args.extend(producer.map(|p| produced(p)).unwrap_or_default());
                }
                return match check_argv(basename(first), &args, cwd, ctx) {
                    Some(hit) => Outcome::Hit(hit),
                    None => Outcome::Pass,
                };
            }
        };
        w = next;
    }
}

/// Что выдаст в конвейер `echo`/`printf`/`ls`/`find` (для `… | xargs rm -rf`).
fn produced(words: &[String]) -> Vec<String> {
    let Some(first) = words.first() else { return Vec::new() };
    let args: Vec<String> = words[1..].iter().filter(|a| !a.starts_with('-')).cloned().collect();
    match basename(first) {
        "echo" | "printf" => args,
        "ls" if args.is_empty() => vec!["*".into()],
        "ls" => args.iter().map(|a| format!("{}/*", a.trim_end_matches('/'))).collect(),
        "find" if !has_filter(&words[1..]) => find_paths(&words[1..]),
        _ => Vec::new(),
    }
}

fn short_flag(args: &[String], long: &str, letters: &[char]) -> bool {
    args.iter().any(|a| a == long || (a.starts_with('-') && !a.starts_with("--") && a[1..].chars().any(|c| letters.contains(&c))))
}

fn operands(args: &[String]) -> Vec<&String> {
    let mut out = Vec::new();
    let mut opts = true;
    for a in args {
        if opts && a == "--" {
            opts = false;
        } else if !opts || !a.starts_with('-') || a == "-" {
            out.push(a);
        }
    }
    out
}

fn check_argv(name: &str, args: &[String], cwd: Option<&Path>, ctx: &Ctx) -> Option<String> {
    let what = || {
        let s = format!("{name} {}", args.join(" "));
        let s = s.trim().to_string();
        if s.chars().count() > 160 {
            format!("{}…", s.chars().take(160).collect::<String>())
        } else {
            s
        }
    };
    if let Some(dev) = redirect_to_device(args) {
        return Some(format!("запись на диск {dev}"));
    }
    let targets = || operands(args).into_iter().filter_map(|t| resolve(t, cwd, ctx)).collect::<Vec<_>>();
    match name {
        "rm" => {
            if args.iter().any(|a| a == "--no-preserve-root") {
                return Some(what());
            }
            let recursive = short_flag(args, "--recursive", &['r', 'R']);
            for (p, glob) in targets() {
                if (recursive && catastrophic(&p, glob, ctx)) || keys(&p, ctx) {
                    return Some(what());
                }
            }
        }
        "shred" | "srm" => {
            for (p, glob) in targets() {
                if keys(&p, ctx) || (glob && catastrophic(&p, glob, ctx)) || block_device(&p) {
                    return Some(what());
                }
            }
        }
        "trash" | "trash-put" | "rmtrash" | "gvfs-trash" => {
            if targets().iter().any(|(p, g)| catastrophic(p, *g, ctx)) {
                return Some(what());
            }
        }
        "gio" | "kioclient" | "kioclient5" | "kioclient6" if args.first().is_some_and(|a| a == "trash" || a == "move" || a == "remove") => {
            if operands(&args[1..]).into_iter().filter_map(|t| resolve(t, cwd, ctx)).any(|(p, g)| catastrophic(&p, g, ctx)) {
                return Some(what());
            }
        }
        "mv" => {
            let ops = operands(args);
            let to_dir = args.iter().any(|a| a == "-t" || a.starts_with("--target-directory"));
            let sources = if to_dir || ops.len() < 2 { ops.clone() } else { ops[..ops.len() - 1].to_vec() };
            for s in sources {
                if let Some((p, glob)) = resolve(s, cwd, ctx) {
                    if core(&p, ctx) || keys(&p, ctx) || (glob && catastrophic(&p, glob, ctx)) {
                        return Some(what());
                    }
                }
            }
        }
        "find" => {
            let deletes = args.iter().enumerate().any(|(i, a)| {
                a == "-delete" || (matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") && args.get(i + 1).is_some_and(|c| matches!(basename(c), "rm" | "shred")))
            });
            if deletes {
                for p in find_paths(args) {
                    if let Some((p, _)) = resolve(&p, cwd, ctx) {
                        if keys(&p, ctx) || (!has_filter(args) && catastrophic(&p, false, ctx)) {
                            return Some(what());
                        }
                    }
                }
            }
        }
        "rsync" => {
            if args.iter().any(|a| a.starts_with("--delete")) {
                if let Some((p, g)) = operands(args).last().and_then(|t| resolve(t, cwd, ctx)) {
                    if catastrophic(&p, g, ctx) {
                        return Some(what());
                    }
                }
            }
        }
        "chmod" | "chown" | "chgrp" | "setfacl" => {
            // Первый операнд — режим или владелец (кроме `--reference=…`).
            let ops = operands(args);
            let skip = usize::from(!args.iter().any(|a| a.starts_with("--reference")));
            let hit = ops.iter().skip(skip).filter_map(|t| resolve(t, cwd, ctx)).any(|(p, g)| catastrophic(&p, g, ctx));
            if short_flag(args, "--recursive", &['R']) && hit {
                return Some(what());
            }
        }
        "dd" => {
            if args.iter().any(|a| a.strip_prefix("of=").is_some_and(|d| block_device(Path::new(d)))) {
                return Some(what());
            }
        }
        "tee" | "cp" | "install" => {
            let ops = operands(args);
            let devs: Vec<&&String> = if name == "tee" { ops.iter().collect() } else { ops.last().into_iter().collect() };
            if devs.iter().any(|d| block_device(Path::new(d.as_str()))) {
                return Some(what());
            }
        }
        "wipefs" => {
            let wipes = short_flag(args, "--all", &['a', 'o']) || args.iter().any(|a| a.starts_with("--offset"));
            if wipes && args.iter().any(|a| block_device(Path::new(a))) {
                return Some(what());
            }
        }
        "blkdiscard" | "cfdisk" | "mkswap" => {
            if args.iter().any(|a| block_device(Path::new(a))) {
                return Some(what());
            }
        }
        "fdisk" | "sfdisk" | "gdisk" | "sgdisk" | "parted" => {
            let read_only = args.iter().any(|a| {
                matches!(a.as_str(), "-l" | "--list" | "-p" | "--print" | "-d" | "--dump" | "-J" | "--json" | "-v" | "--verify" | "-i" | "--info" | "print" | "p")
            });
            if !read_only && args.iter().any(|a| block_device(Path::new(a))) {
                return Some(what());
            }
        }
        n if (n.starts_with("mkfs") || n == "mke2fs" || n == "mkntfs" || n == "mkdosfs") && args.iter().any(|a| block_device(Path::new(a))) => {
            return Some(what());
        }
        _ => {}
    }
    None
}

/// Пути `find` — слова до первого выражения.
fn find_paths(args: &[String]) -> Vec<String> {
    let start = args.iter().take_while(|a| matches!(a.as_str(), "-H" | "-L" | "-P") || a.starts_with("-O") || a.starts_with("-D")).count();
    let paths: Vec<String> = args[start..].iter().take_while(|a| !a.starts_with('-') && *a != "(" && *a != "!").cloned().collect();
    if paths.is_empty() {
        vec![".".into()]
    } else {
        paths
    }
}

/// У `find` есть отбор: удаляется не всё подряд.
fn has_filter(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-name" | "-iname" | "-path" | "-ipath" | "-wholename" | "-iwholename" | "-regex" | "-iregex" | "-newer" | "-newermt" | "-mtime"
                | "-mmin" | "-atime" | "-amin" | "-ctime" | "-cmin" | "-size" | "-empty" | "-user" | "-group" | "-uid" | "-gid" | "-perm"
                | "-inum" | "-samefile" | "-lname" | "-ilname" | "-links" | "-nouser" | "-nogroup"
        )
    })
}

/// `>`, `>>`, `&>`, `2>` на блочное устройство (цель в том же слове или в следующем).
fn redirect_to_device(args: &[String]) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"^(?:\d*|&)>>?\|?(.*)$").expect("regex"));
    for (i, a) in args.iter().enumerate() {
        if let Some(c) = r.captures(a) {
            let t = if c[1].is_empty() { args.get(i + 1).map(String::as_str).unwrap_or("") } else { &c[1] };
            if block_device(Path::new(t)) {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn block_device(p: &Path) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| {
        Regex::new(r"^/dev/(?:sd[a-z]+\d*|hd[a-z]+\d*|vd[a-z]+\d*|xvd[a-z]+\d*|nvme\d+(?:n\d+)?(?:p\d+)?|mmcblk\d+(?:p\d+)?|md\d+|dm-\d+|mapper/.+|disk/.+|r?disk\d+(?:s\d+)?|nbd\d+|sr\d+)$")
            .expect("regex")
    });
    p.to_str().is_some_and(|s| r.is_match(s))
}

// ---------- пути ----------

/// Путь слова: `~`, `$HOME`, `${HOME}`, `$USER`, относительный — от `cwd`; хвост `/*`, `/.*`
/// снимается (`true` — «всё содержимое»). Неизвестные переменные и относительный путь без
/// `cwd` — `None`.
fn resolve(word: &str, cwd: Option<&Path>, ctx: &Ctx) -> Option<(PathBuf, bool)> {
    let mut s = word.to_string();
    let home = ctx.home.to_string_lossy().to_string();
    for v in ["${HOME}", "$HOME"] {
        if let Some(r) = s.strip_prefix(v) {
            s = format!("{home}{r}");
        }
    }
    if let Some(u) = &ctx.user {
        s = s.replace("${USER}", u).replace("$USER", u);
    }
    if s == "~" || s.starts_with("~/") {
        s = format!("{home}{}", &s[1..]);
    }
    if s.contains('$') || s.starts_with('~') || s.is_empty() {
        return None;
    }
    // Git Bash / Windows: `C:\`, `C:/`, `/c/` — корень диска.
    static DRIVE: OnceLock<Regex> = OnceLock::new();
    if DRIVE.get_or_init(|| Regex::new(r"^[A-Za-z]:[\\/]*\*?$").expect("regex")).is_match(&s) {
        return Some((PathBuf::from("/"), s.ends_with('*')));
    }
    let mut glob = false;
    loop {
        let trimmed = s.trim_end_matches('/');
        let stripped = ["/*", "/.*", "/{*,.*}", "/.[!.]*", "/..?*", "/**"].iter().find_map(|g| trimmed.strip_suffix(g));
        match stripped {
            Some(rest) => {
                glob = true;
                s = if rest.is_empty() { "/".into() } else { rest.to_string() };
            }
            None if trimmed == "*" || trimmed == ".*" || trimmed == "**" => {
                glob = true;
                s = ".".into();
            }
            None => break,
        }
    }
    let p = Path::new(&s);
    let p = if p.is_absolute() { p.to_path_buf() } else { cwd?.join(p) };
    Some((normalize(&p), glob))
}

/// Лексическая нормализация: `.`, `..`, `//`.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

/// Временные каталоги: их содержимое можно чистить.
fn temp(p: &Path) -> bool {
    ["/tmp", "/var/tmp", "/private/tmp", "/dev/shm"].iter().any(|t| p == Path::new(t))
}

/// Корень, система, дом целиком: не удалять, не переносить, не менять права рекурсивно.
fn core(p: &Path, ctx: &Ctx) -> bool {
    if temp(p) {
        return false;
    }
    if p == Path::new("/") || p == ctx.home {
        return true;
    }
    let Some(parent) = p.parent() else { return true };
    // Верхний каталог (`/usr`, `/etc`, `/home`, `/c` в Git Bash…) и подкаталоги системных.
    parent == Path::new("/")
        || ["/usr", "/var", "/home", "/Users", "/private", "/System", "/boot", "/lib", "/lib64"].iter().any(|d| parent == Path::new(d))
}

/// Ключи: SSH, GPG, связка ключей, менеджер паролей.
fn keys(p: &Path, ctx: &Ctx) -> bool {
    [".ssh", ".gnupg", ".local/share/keyrings", ".password-store", ".pki"].iter().any(|d| p == ctx.home.join(d))
}

/// Стандартные папки дома (английские и русские имена) и настройки.
const HOME_DIRS: &[&str] = &[
    "Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos", "Public", "Templates", "Рабочий стол", "Документы", "Загрузки",
    "Музыка", "Изображения", "Видео", "Общедоступные", "Шаблоны", ".config", ".local", ".local/share",
];

/// Рекурсивно удалить нельзя: ядро, ключи, стандартные папки дома (`glob` — их содержимое тоже).
fn catastrophic(p: &Path, _glob: bool, ctx: &Ctx) -> bool {
    core(p, ctx) || keys(p, ctx) || HOME_DIRS.iter().any(|d| p == ctx.home.join(d))
}

#[cfg(test)]
#[path = "hard_deny_tests.rs"]
mod tests;
