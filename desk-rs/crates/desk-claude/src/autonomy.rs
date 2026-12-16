//! Режим «в рамках проекта — без вопросов» (`autonomy: "project"` в конфиге панели).
//!
//! Каждый вызов инструмента получает [`Verdict`]:
//! * `Allow` — без карточки: чтение и правки внутри папок проекта (рабочая папка, доп. папки, вложения),
//!   во временной папке и в кэшах сборки (`~/.cache`, `~/.cargo/registry`, данные Godot); чтение
//!   «только для чтения» папок (основное дерево у агента задачи) и тулчейнов; команды Bash без опасных
//!   и сомнительных частей; остальные инструменты (поиск в сети, задачи, MCP);
//! * `Ask` — сомнительное, но не опасное: правка вне папок проекта, запись в основное дерево из
//!   worktree задачи, `git push`, `gh pr create` и `glab mr create` при политике `ask` (у агента задачи доски —
//!   всегда: публикует панель), глобальная установка пакетов и новые зависимости (`yarn add`, `cargo add`,
//!   `pip install <пакет>`), путь через неизвестную переменную или после `cd` в неизвестную папку
//!   (известные `W=/путь`, `T=$(mktemp -d /tmp/…)` подставляются — [`crate::shell_vars`]);
//!   У проектов с автопутём доски такой запрос сначала решает куратор (`board::permits` в desk-server);
//! * `Danger` — только владелец: sudo, форматирование и разметка диска, переписывание истории git,
//!   `reset --hard`/`git clean` не в worktree задачи, удаление вне папок проекта и самой временной папки
//!   (`rm -rf /tmp`, `rm -rf /tmp/*`), `curl … | sh`,
//!   запись `git config`, push в main при политике `ask`, ключи и настройки оболочки и системы.
//!
//! Уровень проекта «всё, кроме опасного» (`autonomy: "all"`, [`Trusted::with_doubtful`]): `Ask` тоже
//! проходит без карточки, к владельцу идёт только `Danger` и публикация при политике git `ask` —
//! PR/MR, push агента задачи доски и push не в явно названную рабочую ветку ([`Trusted::allows`]).
//!
//! Вопросы пользователю (`AskUserQuestion`) и одобрение плана (`ExitPlanMode`) — всегда карточкой.
//! Запреты `disallowed_tools` (force-push, `reset --hard`) действуют в CLI до этого места, и этот режим
//! их не снимает.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::rules::strip_wrappers;
use crate::shell::{self, words};
use crate::shell_vars;
use crate::types::PermissionModeName;

/// Режим, в котором запускать CLI. В проекте с `autonomy` без явного выбора — `default`, а не режим из
/// настроек Claude Code: если там `defaultMode: "auto"`, CLI спрашивает модель-классификатор (Claude через
/// CLIProxy) и при её недоступности отказывает сам, до `can_use_tool`, — правила [`Trusted`] не срабатывают,
/// а модель повторяет отказанный вызов по кругу. В `default` каждый вызов идёт через `can_use_tool`,
/// и безопасные команды проекта пропускает [`Trusted`]. Явный выбор владельца (в том числе «Авто») не меняется.
pub fn launch_mode(requested: Option<PermissionModeName>, trusted: bool) -> Option<PermissionModeName> {
    match requested {
        None if trusted => Some(PermissionModeName::Default),
        other => other,
    }
}

/// Как поступить с вызовом инструмента (порядок: от безопасного к опасному).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Без карточки.
    Allow,
    /// Спросить: у проектов с автопутём доски — сначала куратора, иначе владельца.
    Ask,
    /// Опасно: решает только владелец.
    Danger,
}

use Verdict::{Allow, Ask, Danger};

/// Команда публикует: `git push`, `gh pr create/merge`, `glab mr create/merge`.
fn publishes(command: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[\s;&|(`$])(?:git(?:\s+-\S+(?:\s+[^-\s;&|]\S*)?)*\s+push|gh\s+pr\s+(?:create|merge)|glab\s+mr\s+(?:create|merge))\b").unwrap()
    })
    .is_match(command)
}

fn pr_or_mr() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|[\s;&|(`$])(?:gh\s+pr\s+(?:create|merge)|glab\s+mr\s+(?:create|merge))\b").unwrap())
}

/// Аргументы каждого `git push` до конца его части команды.
fn push_args() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|[\s;&|(`$])git(?:\s+-\S+(?:\s+[^-\s;&|]\S*)?)*\s+push\b([^;&|)`\n]*)").unwrap())
}

/// `git push` в явно названную рабочую ветку: удалённый репозиторий и хотя бы одна ветка, все — не
/// общие (main, master, develop, release…), не `HEAD` без `:ветки`, не `refs/…` (теги); без тегов,
/// `--all`, удаления и ключей со значением.
fn feature_push(args: &str) -> bool {
    let words: Vec<&str> = args.split_whitespace().map(|w| w.trim_matches(|c| c == '"' || c == '\'')).filter(|w| !w.contains(['>', '<'])).collect();
    if words.iter().any(|w| {
        matches!(*w, "--tags" | "--follow-tags" | "--all" | "--mirror" | "--delete" | "-d" | "--prune" | "-o" | "--push-option" | "--repo" | "--receive-pack" | "--exec")
            || w.starts_with("--force")
            || w.starts_with("--repo=")
            || w.starts_with("--push-option=")
    }) {
        return false;
    }
    let refs: Vec<&str> = words.iter().copied().filter(|w| !w.starts_with('-')).skip(1).collect();
    !refs.is_empty()
        && refs.iter().all(|r| {
            let target = r.rsplit(':').next().unwrap_or("");
            let target = target.strip_prefix("refs/heads/").unwrap_or(target);
            !target.is_empty()
                && target != "HEAD"
                && !r.starts_with('+')
                && !target.starts_with("refs/")
                && !target.contains('$')
                && !matches!(target, "main" | "master" | "develop" | "dev" | "development" | "trunk" | "staging" | "stage" | "production" | "prod" | "release")
                && !target.starts_with("release/")
                && !target.starts_with("release-")
        })
}

/// Папки, где «всё можно»: папки проекта плюс временные и кэши сборки.
#[derive(Debug, Clone, Default)]
pub struct Trusted {
    /// Рабочая папка (первой) и остальные папки, где можно писать.
    roots: Vec<PathBuf>,
    /// Только чтение без вопроса (основное дерево у агента задачи): запись туда — `Ask`.
    read_only: Vec<PathBuf>,
    home: PathBuf,
    /// Политика git проекта `merge`: push, `gh pr create/merge` и `glab mr create/merge` без вопроса.
    git_merge: bool,
    /// Уровень «всё, кроме опасного»: сомнительное (`Ask`) без карточки.
    doubtful: bool,
    /// Текущая папка оболочки вызова ([`Trusted::at`]); нет — рабочая папка (первый корень).
    shell_cwd: Option<PathBuf>,
}

/// Текущая папка оболочки из хука PreToolUse: по `tool_use_id` вызова и последняя известная.
#[derive(Debug, Default)]
pub struct ShellCwd {
    by_call: HashMap<String, PathBuf>,
    last: Option<PathBuf>,
}

impl ShellCwd {
    pub fn note(&mut self, tool_use_id: Option<&str>, cwd: &Path) {
        if !cwd.is_absolute() {
            return;
        }
        if let Some(id) = tool_use_id {
            // Хук без запроса разрешения (вызов разрешён сразу) оставляет запись: держим немного.
            if self.by_call.len() >= 64 {
                self.by_call.clear();
            }
            self.by_call.insert(id.to_string(), cwd.to_path_buf());
        }
        self.last = Some(cwd.to_path_buf());
    }

    /// Папка вызова `tool_use_id` (запись убирается), иначе последняя известная.
    pub fn take(&mut self, tool_use_id: Option<&str>) -> Option<PathBuf> {
        tool_use_id.and_then(|id| self.by_call.remove(id)).or_else(|| self.last.clone())
    }
}

impl Trusted {
    /// `roots` — рабочая папка (первой) и доп. папки проекта. Пустой список — режим выключен.
    /// По умолчанию политика git — `merge` (как было до [`Trusted::with_git_merge`]).
    pub fn new(roots: &[String], home: PathBuf) -> Self {
        let roots = roots.iter().filter(|r| !r.is_empty()).map(|r| normalize(&expand(r, &home), None)).collect();
        Self { roots, read_only: Vec::new(), home, git_merge: true, doubtful: false, shell_cwd: None }
    }

    /// Те же правила для вызова, который оболочка выполнит в папке `cwd` (после `cd` агента): от неё
    /// читаются относительные пути и `$PWD`. Папка не меняет, что можно: только куда ведут пути.
    pub fn at(&self, cwd: Option<&Path>) -> Trusted {
        let mut t = self.clone();
        if let Some(c) = cwd.filter(|c| c.is_absolute()) {
            t.shell_cwd = Some(normalize(c, None));
        }
        t
    }

    /// Папки только для чтения (основное дерево репозитория у агента задачи).
    pub fn with_read_only(mut self, dirs: &[String]) -> Self {
        self.read_only = dirs.iter().filter(|r| !r.is_empty()).map(|r| normalize(&expand(r, &self.home), None)).collect();
        self
    }

    /// Политика git проекта: `false` (`ask`) — push и `gh pr create/merge` спрашивают, push в main опасен.
    pub fn with_git_merge(mut self, on: bool) -> Self {
        self.git_merge = on;
        self
    }

    /// Уровень «всё, кроме опасного»: сомнительное (`Ask`) тоже без карточки, к владельцу — только `Danger`.
    /// Вопросы и одобрение плана по-прежнему карточкой.
    pub fn with_doubtful(mut self, on: bool) -> Self {
        self.doubtful = on;
        self
    }

    pub fn enabled(&self) -> bool {
        !self.roots.is_empty()
    }

    /// Разрешить вызов без карточки?
    pub fn allows(&self, tool: &str, input: &Map<String, Value>) -> bool {
        if !self.enabled() || matches!(tool, "AskUserQuestion" | "ExitPlanMode") {
            return false;
        }
        match self.verdict(tool, input) {
            Allow => true,
            // Публикация при политике git `ask` (push, PR/MR) спрашивает и на этом уровне.
            Ask => self.doubtful && (self.git_merge || !input.get("command").and_then(Value::as_str).is_some_and(|c| self.asks_to_publish(c))),
            Danger => false,
        }
    }

    /// Публикация, о которой при политике git `ask` спрашивают и на уровне «всё, кроме опасного»:
    /// PR/MR; у агента задачи доски (есть основное дерево только для чтения) — любой push, публикует
    /// панель; у куратора и чата — push не в явно названную рабочую ветку (без ветки, `HEAD`, теги,
    /// main/master/develop/release…). Push своей ветки (`git push -u origin HEAD:feat/x`) — мелочь.
    fn asks_to_publish(&self, command: &str) -> bool {
        if !publishes(command) {
            return false;
        }
        if !self.read_only.is_empty() || pr_or_mr().is_match(command) {
            return true;
        }
        push_args().captures_iter(command).any(|c| !feature_push(&c[1]))
    }

    /// Решение по вызову (без учёта того, включён ли режим: его спрашивает [`Trusted::allows`]).
    pub fn verdict(&self, tool: &str, input: &Map<String, Value>) -> Verdict {
        let str_of = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_string);
        let file = || str_of("file_path").or_else(|| str_of("notebook_path"));
        match tool {
            "AskUserQuestion" | "ExitPlanMode" => Ask,
            "Read" | "NotebookRead" => file().map_or(Allow, |p| self.path(&p, self.cwd(), false)),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => file().map_or(Allow, |p| self.path(&p, self.cwd(), true)),
            "Grep" | "Glob" | "LS" => str_of("path").map_or(Allow, |p| self.path(&p, self.cwd(), false)),
            "Bash" => str_of("command").map_or(Ask, |c| self.bash(&c)),
            _ => Allow,
        }
    }

    fn cwd(&self) -> Option<&Path> {
        self.shell_cwd.as_deref().or(self.roots.first().map(PathBuf::as_path))
    }

    /// Путь из команды или инструмента: `~` раскрывается, относительный — от `dir` (текущая папка
    /// неизвестна — `None`). С переменными — `None` (не знаем, куда он ведёт): известные уже подставлены
    /// ([`crate::shell_vars`]).
    fn resolve(&self, raw: &str, dir: Option<&Path>) -> Option<PathBuf> {
        let raw = raw.trim_matches(|c| c == '"' || c == '\'');
        // `$HOME/…` — то же, что `~/…`.
        let home_var = ["$HOME", "${HOME}"].iter().find_map(|v| raw.strip_prefix(v)).filter(|r| r.is_empty() || r.starts_with('/')).map(|r| format!("~{r}"));
        let raw = home_var.as_deref().unwrap_or(raw);
        // С подстановкой команды (или `$$`): берём папку до неё (`/tmp/$(basename $f).log` → `/tmp/…`),
        // если дальше нет `..` и переменных вне подстановок.
        let raw = match raw.find(['$', '`']) {
            Some(i) => {
                let tail = substitution().replace_all(&raw[i..], "");
                if tail.contains(['$', '`']) || raw[i..].contains("..") {
                    return None;
                }
                &raw[..=raw[..i].rfind('/')?]
            }
            None => raw,
        };
        if raw.is_empty() {
            return None;
        }
        let p = expand(raw, &self.home);
        if p.is_relative() {
            Some(normalize(&p, Some(dir?)))
        } else {
            Some(normalize(&p, None))
        }
    }

    fn path(&self, raw: &str, dir: Option<&Path>, write: bool) -> Verdict {
        match self.resolve(raw, dir) {
            Some(p) => self.place(&p, write),
            None => Ask,
        }
    }

    /// Можно ли читать (`write: false`) или писать по этому пути.
    fn place(&self, p: &Path, write: bool) -> Verdict {
        if self.hidden(p, write) || (write && protected(p, &self.home)) {
            return Danger;
        }
        if self.writable(p) || (!write && !self.hidden(p, false) && slvs_readable(p, &self.home)) {
            return Allow;
        }
        if !write && (self.read_only.iter().any(|r| p.starts_with(r)) || readable_dirs(&self.home).iter().any(|r| p.starts_with(r))) {
            return Allow;
        }
        Ask
    }

    /// Ключи и данные панели: ни читать, ни писать без владельца. Куратор и чат (не агент задачи доски)
    /// читают без вопроса метрики, доски, журналы и список проектов панели — ключей там нет.
    fn hidden(&self, p: &Path, write: bool) -> bool {
        secret(p, &self.home) && (write || !self.read_only.is_empty() || !slvs_readable(p, &self.home))
    }

    fn writable(&self, p: &Path) -> bool {
        self.roots.iter().any(|r| p.starts_with(r)) || temp_dirs().iter().any(|t| p.starts_with(t)) || cache_dirs(&self.home).iter().any(|c| p.starts_with(c))
    }

    /// Команда Bash: худшее из решений по её частям.
    fn bash(&self, command: &str) -> Verdict {
        let stripped = shell::strip_heredocs(command);
        // `$PWD` до первого `cd` — текущая папка оболочки; известные переменные (`W=/путь`,
        // `T=$(mktemp -d /tmp/…)`) — в текст, до обоих прочтений. Тела here-doc в оболочку
        // (`bash <<'EOF'`) видят свои переменные: тогда без подстановки.
        let script = match self.cwd() {
            Some(c) => shell_vars::with_pwd(&stripped.script, &c.to_string_lossy()),
            None => stripped.script.clone(),
        };
        let vars = shell_vars::expand(&script, stripped.to_shell);
        let command = &vars.text;
        if pipe_to_shell().is_match(command) {
            return Danger;
        }
        // `CDPATH=`/`HOME=` меняют, куда ведут `cd x` и `~`; отдельный дом стенда во временной папке
        // или в папке проекта (`HOME=$(mktemp -d /tmp/…)`) — нет: `~` ведёт туда же, куда можно писать.
        let mut worst = if vars.risky_env && !self.own_home(&vars) { Ask } else { Allow };
        // Оба прочтения команды, у каждого своя текущая папка.
        for segments in shell::readings(command) {
            let mut dir = self.cwd().map(Path::to_path_buf);
            for seg in &segments {
                worst = worst.max(self.segment(&seg.raw, &mut dir));
            }
        }
        // Подстановки `$(…)`, `` `…` ``, `<(…)` и из тел here-doc — отдельными командами (рабочая папка та же).
        for inner in shell::substitutions(command).iter().chain(&stripped.expanded) {
            worst = worst.max(self.bash(inner));
        }
        worst
    }

    /// `HOME=` команды — только своё: каждое значение известно и лежит внутри временной папки или
    /// папки проекта (не сама временная папка), `CDPATH` не трогают.
    fn own_home(&self, vars: &shell_vars::Expanded) -> bool {
        !vars.cdpath
            && !vars.home.is_empty()
            && vars.home.iter().all(|v| {
                self.resolve(v, self.cwd()).is_some_and(|p| !temp_dirs().contains(&p) && (temp_dirs().iter().any(|t| p.starts_with(t)) || self.roots.iter().any(|r| p.starts_with(r))))
            })
    }

    /// Одна часть команды; `dir` — текущая папка (меняется `cd`).
    fn segment(&self, seg: &str, dir: &mut Option<PathBuf>) -> Verdict {
        let mut w = words(seg.trim().trim_start_matches(['(', '{']).trim());
        while w.first().is_some_and(|x| matches!(x.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "{" | "(" | "exec")) {
            w.remove(0);
        }
        // Перенаправления: запись — как запись файла, чтение (`<`, here-doc) не важно.
        let mut verdict = Allow;
        let mut args: Vec<String> = Vec::new();
        let mut i = 0;
        while i < w.len() {
            let x = &w[i];
            if let Some(c) = redirect().captures(x) {
                let target = if c[2].is_empty() {
                    i += 1;
                    w.get(i).cloned().unwrap_or_default()
                } else {
                    c[2].to_string()
                };
                verdict = verdict.max(self.redirect_target(&target, dir.as_deref()));
            } else if x.starts_with('<') || (x.len() > 1 && x.chars().next().is_some_and(|c| c.is_ascii_digit()) && x[1..].starts_with('<')) {
                if matches!(x.trim_start_matches(|c: char| c.is_ascii_digit()), "<" | "<<" | "<<<" | "<<-") {
                    i += 1;
                }
            } else {
                args.push(x.clone());
            }
            i += 1;
        }
        let w = unwrap_command(&args.join(" "));
        let Some(first) = w.first() else { return verdict };
        // Ключи и пароли не читает и не копирует ни одна команда.
        if w[1..].iter().filter(|a| a.contains('/') || a.starts_with('~')).any(|a| self.resolve(a, dir.as_deref()).is_some_and(|p| self.hidden(&p, false))) {
            return Danger;
        }
        let cmd = basename(first.trim_matches(|c| c == '"' || c == '\''));
        let rest = &w[1..];
        let line = w.join(" ");
        verdict.max(match cmd {
            "cd" | "pushd" => {
                // `cd -` и `pushd` без папки — в прежнюю папку, по тексту не узнать.
                *dir = match rest.iter().find(|a| !a.starts_with('-')) {
                    _ if rest.iter().any(|a| a == "-") => None,
                    None if cmd == "pushd" => None,
                    None => Some(self.home.clone()),
                    Some(a) => self.resolve(a, dir.as_deref()),
                };
                Allow
            }
            "popd" => {
                *dir = None;
                Allow
            }
            "rm" | "rmdir" | "shred" | "unlink" | "trash" | "trash-put" | "gtrash" => self.removal(&plain(rest), dir.as_deref()),
            // Удаление в корзину — то же удаление: `gio trash|remove`, `kioclient move <путь> trash:/`.
            "gio" if rest.first().is_some_and(|a| a == "trash" || a == "remove") => self.removal(&plain(&rest[1..]), dir.as_deref()),
            "kioclient" | "kioclient5" | "kioclient6" if rest.first().is_some_and(|a| a == "move" || a == "mv") && rest.last().is_some_and(|a| a.starts_with("trash:")) => {
                let args = plain(&rest[1..]);
                self.removal(&args[..args.len().saturating_sub(1)], dir.as_deref())
            }
            "truncate" => self.writes(&plain_skip(rest, &["-s", "--size", "-r", "--reference"]), dir.as_deref(), Ask),
            "mv" => self.writes(&plain_skip(rest, &["-t", "--target-directory", "-S", "--suffix"]), dir.as_deref(), Ask).max(target_dir(rest).map_or(Allow, |t| self.path(&t, dir.as_deref(), true))),
            "cp" | "ln" | "install" | "rsync" | "scp" => self.copy(rest, dir.as_deref()),
            "tee" => self.writes(&plain(rest), dir.as_deref(), Ask),
            "sed" | "perl" if rest.iter().any(|a| a.starts_with("-i") || a == "--in-place" || (a.starts_with("-p") && a.contains('i'))) => {
                let files = sed_files(rest);
                self.writes(&files, dir.as_deref(), Ask)
            }
            "touch" | "mkdir" => {
                let args = plain_skip(rest, &["-m", "--mode", "-d", "--date", "-r", "--reference", "-t"]);
                args.iter().map(|a| if self.path(a, dir.as_deref(), true) == Danger { Danger } else { Allow }).max().unwrap_or(Allow)
            }
            "chmod" | "chown" | "chgrp" => {
                if rest.iter().any(|a| a == "-R" || a == "--recursive" || (a.starts_with('-') && !a.starts_with("--") && a.contains('R'))) {
                    Danger
                } else {
                    let args = plain(rest);
                    self.writes(args.get(1..).unwrap_or(&[]), dir.as_deref(), Ask)
                }
            }
            "find" => self.find(rest, dir.as_deref()),
            "xargs" => self.xargs(rest, dir),
            "git" => self.git(rest, dir.as_deref()),
            "gh" => self.gh(rest),
            "glab" => self.glab(rest),
            "docker" | "podman" => self.docker(rest, dir.as_deref()),
            "sh" | "bash" | "zsh" | "dash" => match rest.iter().position(|a| a == "-c") {
                Some(p) => rest.get(p + 1).map_or(Allow, |c| self.bash(c.trim_matches(|ch| ch == '"' || ch == '\''))),
                None => Allow,
            },
            "eval" | "source" | "." if rest.iter().any(|a| a.contains('$')) => Ask,
            "kill" if rest.last().is_some_and(|a| a == "-1" || a == "1") => Danger,
            "npm" | "pnpm" if rest.iter().any(|a| a == "-g" || a == "--global") && rest.iter().any(|a| matches!(a.as_str(), "i" | "install" | "add" | "uninstall" | "remove" | "rm" | "un" | "link")) => Ask,
            "yarn" if rest.first().is_some_and(|a| a == "global") => Ask,
            "pip" | "pip3" | "uv" if rest.iter().any(|a| a == "--user" || a == "--break-system-packages" || a == "--system") => Ask,
            "cargo" if rest.first().is_some_and(|a| a == "install" || a == "uninstall") => Ask,
            // Новая зависимость из сети; установка по lock-файлу и манифесту (`yarn`, `npm ci`,
            // `npm install`, `pip install -r …`, `pip install -e .`) — без вопроса.
            "yarn" | "pnpm" | "bun" | "uv" | "poetry" | "pdm" | "deno" if rest.iter().any(|a| a == "add") => Ask,
            "npm" | "pnpm" | "bun" if installs_packages(rest, &["i", "install", "in", "isntall"]) => Ask,
            "cargo" if rest.first().is_some_and(|a| a == "add") => Ask,
            "pip" | "pip3" if installs_packages(rest, &["install"]) => Ask,
            "uv" if rest.first().is_some_and(|a| a == "pip") && installs_packages(&rest[1..], &["install"]) => Ask,
            "python" | "python3" if rest.len() > 2 && rest[0] == "-m" && rest[1] == "pip" && installs_packages(&rest[2..], &["install"]) => Ask,
            "go" if rest.first().is_some_and(|a| a == "get" || a == "install") => Ask,
            "gem" if rest.first().is_some_and(|a| a == "install") => Ask,
            "composer" if rest.first().is_some_and(|a| a == "require") => Ask,
            "tar" | "bsdtar" => self.tar(rest, dir.as_deref()),
            "unzip" => {
                let dest = rest.iter().position(|a| a == "-d").and_then(|i| rest.get(i + 1)).cloned().unwrap_or_else(|| ".".into());
                self.writes(&[dest], dir.as_deref(), Ask)
            }
            "rustup" if rest.first().is_some_and(|a| matches!(a.as_str(), "install" | "uninstall" | "update" | "default" | "self" | "set")) => Ask,
            "apt" | "apt-get" | "aptitude" | "pacman" | "yay" | "paru" | "dnf" | "yum" | "zypper" | "brew" | "snap" | "flatpak" | "pipx" => {
                // Запросы (`pacman -Qip пакет.zst`, `-Qoq файл`) только читают базу пакетов.
                let query = matches!(cmd, "pacman" | "yay" | "paru") && rest.iter().filter(|a| a.starts_with('-') && !a.starts_with("--")).all(|a| a.starts_with("-Q")) && rest.iter().any(|a| a.starts_with("-Q"));
                if query || rest.iter().any(|a| matches!(a.as_str(), "list" | "search" | "show" | "info" | "policy" | "-Ss" | "-Si")) {
                    Allow
                } else {
                    Ask
                }
            }
            _ if danger().iter().any(|r| r.is_match(&line)) => Danger,
            _ => Allow,
        })
    }

    fn redirect_target(&self, target: &str, dir: Option<&Path>) -> Verdict {
        let t = target.trim_matches(|c| c == '"' || c == '\'');
        if t.starts_with('&') || matches!(t, "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty") {
            Allow
        } else {
            self.path(t, dir, true)
        }
    }

    /// Запись по путям: внутри — да, ключи и система — опасно, остальное — `outside`.
    fn writes(&self, paths: &[String], dir: Option<&Path>, outside: Verdict) -> Verdict {
        paths
            .iter()
            .map(|a| match self.path(a, dir, true) {
                Ask => outside,
                v => v,
            })
            .max()
            .unwrap_or(Allow)
    }

    /// Удаление: только в папках, где можно писать; в «только для чтения» — спросить; вне — опасно.
    /// Сама рабочая папка (или папка над ней) — опасно: это удаление всего проекта.
    fn removal(&self, paths: &[String], dir: Option<&Path>) -> Verdict {
        self.removal_at(paths, dir, false)
    }

    /// `contents_only` — удаляется найденное внутри путей (`find . -delete`), не сами пути.
    fn removal_at(&self, paths: &[String], dir: Option<&Path>, contents_only: bool) -> Verdict {
        paths
            .iter()
            .map(|a| {
                let a = a.trim_matches(|c| c == '"' || c == '\'');
                if a == "/" || a == "/*" || (a.starts_with('/') && a.contains('*') && a.matches('/').count() < 3 && !own_temp_glob(a)) {
                    return Danger;
                }
                match self.resolve(a, dir) {
                    None => Ask,
                    Some(p) if p.parent().is_none() || p == self.home => Danger,
                    Some(p) if secret(&p, &self.home) || protected(&p, &self.home) => Danger,
                    Some(p) if !contents_only && self.roots.iter().any(|r| r.starts_with(&p)) => Danger,
                    // Сама временная папка и глоб прямо в ней (`cd /tmp && rm -rf *`) — чужие файлы и
                    // сессии; выборочно найденное в ней (`find /tmp -name … -delete`) — спросить.
                    Some(p) if temp_dirs().contains(&p) => {
                        if contents_only {
                            Ask
                        } else {
                            Danger
                        }
                    }
                    // Глоб прямо во временной папке — опасно, кроме своего префикса (`/tmp/ba26-stand-*`).
                    Some(p) if p.file_name().is_some_and(|n| n.to_string_lossy().contains(['*', '?', '['])) && p.parent().is_some_and(|d| temp_dirs().iter().any(|t| t == d)) && !own_temp_glob(&p.to_string_lossy()) => Danger,
                    // Весь кэш задач панели разом — не своя сборка.
                    Some(p) if !contents_only && self.home.join(".config/slvs/cache").starts_with(&p) => Danger,
                    Some(p) if self.writable(&p) => Allow,
                    Some(p) if self.read_only.iter().any(|r| p.starts_with(r)) => Ask,
                    Some(_) => Danger,
                }
            })
            .max()
            .unwrap_or(Allow)
    }

    /// `cp`/`ln`/`install`/`rsync`: важна папка назначения; ключи наружу не копировать.
    fn copy(&self, rest: &[String], dir: Option<&Path>) -> Verdict {
        let args = plain_skip(rest, &["-t", "--target-directory", "-S", "--suffix", "-m", "--mode", "-o", "-g", "-e", "--exclude", "--include", "-T"]);
        let dest = target_dir(rest).or_else(|| if args.len() >= 2 { args.last().cloned() } else { None });
        let sources: Vec<&String> = args.iter().filter(|a| Some(*a) != dest.as_ref()).collect();
        let mut v = Allow;
        for s in sources {
            if let Some(p) = self.resolve(s, dir) {
                if secret(&p, &self.home) {
                    v = Danger;
                }
            }
        }
        let Some(dest) = dest else { return v };
        // rsync/scp на другую машину (`host:путь`).
        if dest.contains(':') && !dest.starts_with('/') && !dest.starts_with('.') {
            return v.max(Ask);
        }
        v.max(self.path(&dest, dir, true))
    }

    /// `tar`: распаковка пишет в `-C`/`--directory` (по умолчанию — в текущую папку), создание —
    /// в архив `-f`.
    fn tar(&self, rest: &[String], dir: Option<&Path>) -> Verdict {
        let (mut modes, mut dests, mut archive) = (String::new(), Vec::new(), None);
        let mut i = 0;
        while i < rest.len() {
            let a = &rest[i];
            if let Some(long) = a.strip_prefix("--") {
                let (k, v) = long.split_once('=').map_or((long, None), |(k, v)| (k, Some(v.to_string())));
                match k {
                    "extract" | "get" => modes.push('x'),
                    "create" | "append" | "update" => modes.push('c'),
                    "directory" | "file" => {
                        let v = v.or_else(|| {
                            i += 1;
                            rest.get(i).cloned()
                        });
                        if k == "file" {
                            archive = v;
                        } else {
                            dests.extend(v);
                        }
                    }
                    _ => {}
                }
            } else if a.starts_with('-') && a.len() > 1 || (i == 0 && !a.starts_with('-')) {
                // `-xzf a.tar`, `-C/tmp/x`, старый вид `xzf a.tar -C dir`: значения — следующими словами.
                let dash = a.starts_with('-');
                let cluster = a.trim_start_matches('-');
                for (k, ch) in cluster.char_indices() {
                    match ch {
                        'x' => modes.push('x'),
                        'c' | 'r' | 'u' | 'A' => modes.push('c'),
                        'f' | 'C' => {
                            let attached = &cluster[k + 1..];
                            let v = if dash && !attached.is_empty() {
                                Some(attached.to_string())
                            } else {
                                i += 1;
                                rest.get(i).cloned()
                            };
                            if ch == 'f' {
                                archive = v;
                            } else {
                                dests.extend(v);
                            }
                            if dash && !attached.is_empty() {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            i += 1;
        }
        let mut v = Allow;
        if modes.contains('x') {
            if dests.is_empty() {
                dests.push(".".into());
            }
            v = v.max(self.writes(&dests, dir, Ask));
        }
        if modes.contains('c') {
            v = v.max(self.writes(&archive.into_iter().filter(|a| a != "-").collect::<Vec<_>>(), dir, Ask));
        }
        v
    }

    fn find(&self, rest: &[String], dir: Option<&Path>) -> Verdict {
        let roots: Vec<String> = rest.iter().take_while(|a| !a.starts_with('-') && *a != "(" && *a != "!" && *a != "\\(").cloned().collect();
        let roots = if roots.is_empty() { vec![".".to_string()] } else { roots };
        let mut v = Allow;
        let removal = || self.removal_at(&roots, dir, true);
        if rest.iter().any(|a| a == "-delete") {
            v = v.max(removal());
        }
        for (i, a) in rest.iter().enumerate() {
            if matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                let inner = rest.get(i + 1).map(|c| basename(c).to_string()).unwrap_or_default();
                v = v.max(match inner.as_str() {
                    c if READ_ONLY_CMDS.contains(&c) => Allow,
                    "rm" | "rmdir" | "shred" | "unlink" => removal(),
                    _ => Ask,
                });
            }
        }
        v
    }

    /// `xargs <команда>`: аргументы неизвестны, поэтому удаление и оболочка — спросить.
    fn xargs(&self, rest: &[String], dir: &mut Option<PathBuf>) -> Verdict {
        let mut i = 0;
        while i < rest.len() && rest[i].starts_with('-') {
            let f = rest[i].as_str();
            i += if matches!(f, "-I" | "-n" | "-P" | "-d" | "-L" | "-s" | "-a" | "-E" | "--max-args" | "--max-procs" | "--delimiter") { 2 } else { 1 };
        }
        let inner = &rest[i.min(rest.len())..];
        let Some(first) = inner.first() else { return Allow };
        let v = self.segment(&inner.join(" "), &mut dir.clone());
        match basename(first) {
            "rm" | "rmdir" | "shred" | "unlink" | "mv" | "sh" | "bash" | "zsh" | "eval" | "kill" => v.max(Ask),
            _ => v,
        }
    }

    fn git(&self, rest: &[String], dir: Option<&Path>) -> Verdict {
        let mut i = 0;
        let mut here = dir.map(Path::to_path_buf);
        while i < rest.len() && rest[i].starts_with('-') {
            match rest[i].as_str() {
                "-C" => {
                    here = rest.get(i + 1).and_then(|p| self.resolve(p, here.as_deref()));
                    i += 2;
                }
                "-c" | "--git-dir" | "--work-tree" | "--namespace" => i += 2,
                _ => i += 1,
            }
        }
        let Some(sub) = rest.get(i).map(String::as_str) else { return Allow };
        let args = &rest[i + 1..];
        let has = |f: &[&str]| args.iter().any(|a| f.contains(&a.as_str()));
        let in_worktree = here.as_deref().is_some_and(is_task_worktree);
        // Основное дерево у агента задачи — только читать: git, который меняет его ветку, индекс или
        // файлы, спрашивает (свои коммиты — в worktree задачи).
        let read_only_here = here.as_deref().is_some_and(|h| self.read_only.iter().any(|r| h.starts_with(r)) && !self.roots.iter().any(|r| h.starts_with(r)));
        let main_write = read_only_here
            && matches!(sub, "add" | "rm" | "mv" | "commit" | "merge" | "rebase" | "cherry-pick" | "revert" | "am" | "apply" | "restore" | "checkout" | "switch" | "reset" | "stash" | "pull" | "tag" | "notes" | "clean");
        let floor = if main_write { Ask } else { Allow };
        floor.max(match sub {
            "push" => {
                if has(&["--force", "-f", "--force-with-lease", "--mirror", "--delete", "-d", "--prune"])
                    || args.iter().any(|a| a.starts_with("--force") || (a.starts_with(':') && a.len() > 1) || (a.starts_with('+') && a.len() > 1))
                {
                    Danger
                } else if self.git_merge {
                    Allow
                } else if args.iter().any(|a| matches!(a.rsplit(':').next(), Some("main" | "master"))) {
                    Danger
                } else {
                    Ask
                }
            }
            "reset" if has(&["--hard", "--merge", "--keep"]) => {
                if in_worktree {
                    Allow
                } else {
                    Danger
                }
            }
            "clean" => {
                if has(&["-n", "--dry-run"]) || in_worktree {
                    Allow
                } else {
                    Danger
                }
            }
            "config" => {
                let reads = has(&["--get", "--get-all", "--get-regexp", "--list", "-l", "--show-origin", "--show-scope", "--name-only"]);
                let writes = has(&["--add", "--unset", "--unset-all", "--replace-all", "--rename-section", "--remove-section", "-e", "--edit", "set", "unset"]);
                let positional = args.iter().filter(|a| !a.starts_with('-')).count();
                if !writes && (reads || positional <= 1) {
                    Allow
                } else {
                    Danger
                }
            }
            "branch" if args.iter().any(|a| a == "-D" || (a == "-d" && has(&["--force", "-f"])) || a == "--delete" && has(&["--force"])) => Danger,
            "filter-branch" | "filter-repo" | "update-ref" | "replace" => Danger,
            "reflog" if has(&["expire", "delete"]) => Danger,
            "gc" if args.iter().any(|a| a.starts_with("--prune")) => Danger,
            "stash" if has(&["clear"]) => Ask,
            // `git archive -o файл` пишет файл.
            "archive" => {
                let out = args.iter().enumerate().find_map(|(k, a)| match a.as_str() {
                    "-o" | "--output" => args.get(k + 1).cloned(),
                    _ => a.strip_prefix("--output=").map(String::from),
                });
                out.map_or(Allow, |o| self.path(&o, here.as_deref(), true))
            }
            _ => Allow,
        })
    }

    /// `docker`/`podman`: контейнер с лимитом памяти (`--memory`), тома только из папок, где можно
    /// писать (`:ro` — откуда можно читать), без `--privileged`, устройств и пространств хоста.
    /// Без лимита — спросить: контейнер без него может занять всю память машины, где идут соседние
    /// агенты. Чужой демон (`-H`, `--context`) и `prune` (общие образы и тома) — спросить.
    fn docker(&self, rest: &[String], dir: Option<&Path>) -> Verdict {
        let mut i = 0;
        while i < rest.len() && rest[i].starts_with('-') {
            if matches!(rest[i].as_str(), "-H" | "--host" | "-c" | "--context") || rest[i].starts_with("--host=") || rest[i].starts_with("--context=") {
                return Ask;
            }
            i += if matches!(rest[i].as_str(), "--config" | "-l" | "--log-level") { 2 } else { 1 };
        }
        let mut sub = rest[i.min(rest.len())..].iter().map(String::as_str);
        let (first, second) = (sub.next().unwrap_or(""), sub.next().unwrap_or(""));
        if first == "prune" || second == "prune" {
            return Ask;
        }
        let args = match (first, second) {
            ("run" | "create", _) => &rest[i + 1..],
            ("container", "run" | "create") => &rest[i + 2..],
            _ => return Allow,
        };
        let value = |k: usize, a: &str, long: &str| a.strip_prefix(&format!("{long}=")).map(str::to_string).or_else(|| (a == long).then(|| args.get(k + 1).cloned()).flatten());
        let mut v = Allow;
        let mut limited = false;
        for (k, a) in args.iter().enumerate() {
            if !a.starts_with('-') && k > 0 && !args[k - 1].starts_with('-') {
                break; // образ и команда контейнера
            }
            let a = a.as_str();
            if a == "--privileged" || a.starts_with("--cap-add") || a.starts_with("--device") || a.starts_with("--security-opt") {
                return Ask;
            }
            for ns in ["--pid", "--userns", "--ipc", "--uts", "--cgroupns"] {
                if value(k, a, ns).is_some_and(|x| x == "host") {
                    return Ask;
                }
            }
            if a == "-m" || value(k, a, "--memory").is_some() || (a.starts_with("-m") && a.len() > 2) {
                limited = true;
            }
            let spec = if a == "-v" { args.get(k + 1).cloned() } else { value(k, a, "--volume").or_else(|| a.strip_prefix("-v").filter(|x| !x.is_empty()).map(str::to_string)) };
            if let Some(spec) = spec {
                let spec = spec.trim_matches(|c| c == '"' || c == '\'');
                let mut parts = spec.split(':');
                let src = parts.next().unwrap_or("");
                let ro = parts.nth(1).is_some_and(|o| o.split(',').any(|o| o == "ro" || o == "readonly"));
                // Именованный том — не папка хоста.
                if src.starts_with(['/', '.', '~', '$']) {
                    v = v.max(self.path(src, dir, !ro));
                }
            }
            if let Some(m) = value(k, a, "--mount") {
                let m = m.trim_matches(|c| c == '"' || c == '\'');
                let field = |names: &[&str]| m.split(',').find_map(|kv| kv.split_once('=').filter(|(n, _)| names.contains(n)).map(|x| x.1.to_string()));
                let ro = m.split(',').any(|kv| kv == "readonly" || kv == "ro" || kv == "readonly=true" || kv == "ro=true");
                if field(&["type"]).as_deref() == Some("bind") {
                    v = v.max(field(&["source", "src"]).map_or(Ask, |src| self.path(&src, dir, !ro)));
                }
            }
        }
        if matches!((first, second), ("run", _) | ("container", "run")) && !limited {
            v = v.max(Ask);
        }
        v
    }

    fn gh(&self, rest: &[String]) -> Verdict {
        let pos: Vec<&str> = rest.iter().filter(|a| !a.starts_with('-')).map(String::as_str).collect();
        match (pos.first().copied(), pos.get(1).copied()) {
            (Some("pr"), Some("create" | "merge")) if !self.git_merge => Ask,
            (Some("repo"), Some("delete" | "archive" | "rename" | "edit")) => Danger,
            (Some("release"), Some("delete")) => Danger,
            (Some("auth"), Some("token" | "login" | "logout" | "refresh" | "setup-git")) => Ask,
            (Some("secret" | "variable"), Some("set" | "delete" | "remove")) => Ask,
            (Some("api"), _) => {
                let method = rest.iter().position(|a| a == "-X" || a == "--method").and_then(|i| rest.get(i + 1)).map(|m| m.to_uppercase());
                match method.as_deref() {
                    Some("DELETE") => Danger,
                    Some("POST" | "PUT" | "PATCH") => Ask,
                    _ => Allow,
                }
            }
            _ => Allow,
        }
    }

    /// GitLab CLI: как `gh` — `mr create/merge` публикуют (при `ask` спросить), удаление репозитория
    /// и релиза опасно, вход и переменные CI — спросить.
    fn glab(&self, rest: &[String]) -> Verdict {
        let pos: Vec<&str> = rest.iter().filter(|a| !a.starts_with('-')).map(String::as_str).collect();
        match (pos.first().copied(), pos.get(1).copied()) {
            (Some("mr"), Some("create" | "merge")) if !self.git_merge => Ask,
            (Some("repo"), Some("delete" | "archive" | "transfer")) => Danger,
            (Some("release"), Some("delete")) => Danger,
            (Some("auth"), Some("login" | "logout")) => Ask,
            (Some("variable"), Some("set" | "delete" | "update")) => Ask,
            (Some("api"), _) => {
                let method = rest.iter().position(|a| a == "-X" || a == "--method").and_then(|i| rest.get(i + 1)).map(|m| m.to_uppercase());
                match method.as_deref() {
                    Some("DELETE") => Danger,
                    Some("POST" | "PUT" | "PATCH") => Ask,
                    _ => Allow,
                }
            }
            _ => Allow,
        }
    }
}

/// Команды, которые ничего не меняют: их можно звать из `find -exec`.
const READ_ONLY_CMDS: &[&str] = &["grep", "egrep", "fgrep", "rg", "cat", "head", "tail", "wc", "ls", "stat", "file", "md5sum", "sha1sum", "sha256sum", "du", "echo", "printf", "basename", "dirname", "realpath", "readlink", "test", "["];

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Аргументы без флагов.
fn plain(rest: &[String]) -> Vec<String> {
    plain_skip(rest, &[])
}

/// Аргументы без флагов и без значений флагов из `with_value`.
fn plain_skip(rest: &[String], with_value: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut only_args = false;
    while i < rest.len() {
        let a = &rest[i];
        if only_args || !a.starts_with('-') || a == "-" {
            out.push(a.clone());
        } else if a == "--" {
            only_args = true;
        } else if with_value.contains(&a.as_str()) {
            i += 1;
        }
        i += 1;
    }
    out
}

/// `npm i <пакет>`, `pip install <пакет>`: после подкоманды из `subs` есть пакет — аргумент, который
/// не путь (`.`, `./x`, `/x`) и не значение флага (`-r requirements.txt`, `-e .`).
fn installs_packages(rest: &[String], subs: &[&str]) -> bool {
    let args = plain_skip(
        rest,
        &["-r", "--requirement", "-c", "--constraint", "-e", "--editable", "-t", "--target", "--prefix", "-i", "--index-url", "--extra-index-url", "-f", "--find-links", "-w", "--workspace", "--filter", "-C", "--dir", "--cwd"],
    );
    let Some(at) = args.iter().position(|a| subs.contains(&a.as_str())) else { return false };
    args[at + 1..].iter().any(|a| !a.starts_with('.') && !a.starts_with('/'))
}

/// `$(…)`, `` `…` ``, `$$` в пути: их убираем, чтобы найти переменные вне подстановок. Подстановка
/// бывает оборвана на границе слова (`/tmp/$(basename`, `/tmp/$` в прочтении оболочки) — до конца.
fn substitution() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\$\([^()]*(?:\)|$)|`[^`]*`?|\$\$|\$$").expect("regex"))
}

/// `-t DIR` / `--target-directory=DIR`.
fn target_dir(rest: &[String]) -> Option<String> {
    for (i, a) in rest.iter().enumerate() {
        if a == "-t" || a == "--target-directory" {
            return rest.get(i + 1).cloned();
        }
        if let Some(d) = a.strip_prefix("--target-directory=") {
            return Some(d.to_string());
        }
    }
    None
}

/// Файлы `sed -i`: без флагов, без скрипта (первый аргумент, если нет `-e`/`-f`).
fn sed_files(rest: &[String]) -> Vec<String> {
    let has_script_flag = rest.iter().any(|a| a == "-e" || a == "-f" || a == "--expression" || a == "--file");
    let args = plain_skip(rest, &["-e", "-f", "--expression", "--file", "-l", "--line-length"]);
    if has_script_flag {
        args
    } else {
        args.into_iter().skip(1).collect()
    }
}

/// Обёртки (`env`, `timeout`, `nice`, `xvfb-run -a`, `ionice -c3`) снимаются, остаётся сама команда.
fn unwrap_command(segment: &str) -> Vec<String> {
    let mut cur = strip_wrappers(segment);
    loop {
        let w = words(&cur);
        let Some(first) = w.first() else { return w };
        let skip_values: &[&str] = match basename(first) {
            "xvfb-run" => &["-s", "--server-args", "-n", "--server-num", "-e", "--error-file", "-f", "--auth-file", "-p", "--xauth-protocol", "-w", "--wait"],
            "ionice" => &["-c", "-n", "-p", "-t"],
            "taskset" | "chrt" | "flock" | "setsid" | "unbuffer" | "caffeinate" | "dbus-run-session" => &[],
            _ => return w,
        };
        let mut i = 1;
        while i < w.len() && w[i].starts_with('-') {
            i += if skip_values.contains(&w[i].as_str()) { 2 } else { 1 };
        }
        if basename(first) == "taskset" && i < w.len() {
            i += 1; // маска CPU
        }
        if i >= w.len() {
            return w;
        }
        cur = strip_wrappers(&w[i..].join(" "));
    }
}

/// `>`, `>>`, `2>`, `&>`, `>|` с целью в том же слове или в следующем.
fn redirect() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(\d*|&)>>?\|?(.*)$").expect("regex"))
}

/// Worktree задачи доски (`<данные панели>/slvs/worktrees/…`, прежние `<репозиторий>/.slvs/worktrees/…`,
/// `.agtx/worktrees/…`, `.claude/worktrees/…`): там `reset --hard` и `git clean` никого не задевают.
fn is_task_worktree(p: &Path) -> bool {
    let s = p.to_string_lossy();
    ["/slvs/worktrees/", "/.slvs/worktrees/", "/.agtx/worktrees/", "/.claude/worktrees/"].iter().any(|m| s.contains(m))
}

fn danger() -> &'static [Regex] {
    static D: OnceLock<Vec<Regex>> = OnceLock::new();
    D.get_or_init(|| {
        [
            r"^(sudo|su|doas|pkexec|runuser)\b",
            r"^(dd|mkfs\S*|fdisk|sfdisk|cfdisk|gdisk|sgdisk|parted|wipefs|mount|umount|swapon|swapoff|mkswap|losetup|cryptsetup|lvremove|vgremove|pvremove|blkdiscard|hdparm)\b",
            r"^(shutdown|reboot|poweroff|halt|init|telinit)\b",
            r"^systemctl\b.*\b(stop|disable|mask|poweroff|reboot|halt|kill)\b",
            r"^crontab\b(\s+-[re]|\s+[^-\s])",
            r"^(useradd|userdel|usermod|passwd|chpasswd|visudo|iptables|nft|ufw)\b",
            r"^(nc|ncat|socat)\b.*\s-(e|c)\b",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("regex"))
        .collect()
    })
}

/// `curl … | sh`, `wget -O- … | bash` — исполнение скачанного.
fn pipe_to_shell() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b(curl|wget)\b[^|;&]*\|\s*(sudo\s+)?(ba|z|da|fi)?sh\b").expect("regex"))
}

fn temp_dirs() -> &'static [PathBuf] {
    static T: OnceLock<Vec<PathBuf>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v = vec![PathBuf::from("/tmp"), PathBuf::from("/var/tmp")];
        let sys = normalize(&std::env::temp_dir(), None);
        if !v.contains(&sys) {
            v.push(sys);
        }
        v
    })
}

/// Глоб в самой временной папке со своим буквальным префиксом от 3 знаков (`/tmp/ba26-home-*`):
/// это свои стенды и сборки задачи, а не `/tmp/*` или `/tmp/.*`.
fn own_temp_glob(a: &str) -> bool {
    temp_dirs().iter().any(|t| {
        let Some(name) = a.strip_prefix(&*t.to_string_lossy()).and_then(|r| r.strip_prefix('/')) else { return false };
        let prefix = name.split(['*', '?', '[']).next().unwrap_or("");
        !name.contains('/') && !prefix.starts_with('.') && prefix.chars().count() >= 3
    })
}

/// Кэши сборки: читать и писать без вопроса (Godot, cargo, npm, yarn, pip, кэш задач панели).
fn cache_dirs(home: &Path) -> Vec<PathBuf> {
    [".cache", ".local/share/godot", ".cargo/registry", ".cargo/git", ".npm", ".yarn", ".gradle", ".m2", ".config/slvs/cache"].iter().map(|d| home.join(d)).collect()
}

/// Папки панели под `~/.config/slvs` без ключей: кэш сборки задач, вложения и worktree задач (корни сессий).
fn slvs_open(p: &Path, home: &Path) -> bool {
    let base = home.join(".config/slvs");
    ["cache", "uploads", "worktrees"].iter().any(|d| p.starts_with(base.join(d)))
}

/// Данные панели без ключей: метрики, доски, журналы, расход, список проектов (`~/.config/slvs/…`).
fn slvs_readable(p: &Path, home: &Path) -> bool {
    let base = home.join(".config/slvs");
    ["metrics", "boards", "logs", "usage", "projects.json"].iter().any(|d| p.starts_with(base.join(d)))
}

/// Читать без вопроса: тулчейны и настройки агента (кроме ключей — см. [`secret`]).
fn readable_dirs(home: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [".cargo", ".rustup", ".local/share/godot", ".claude", ".config/godot", ".local/share/Steam/steamapps/common"].iter().map(|d| home.join(d)).collect();
    v.extend(["/usr/include", "/usr/share/doc", "/usr/lib/rustlib", "/usr/share/godot"].map(PathBuf::from));
    v
}

/// Ключи и пароли: ни читать, ни писать без владельца.
fn secret(p: &Path, home: &Path) -> bool {
    let keys = [".ssh", ".gnupg", ".aws", ".netrc", ".git-credentials", ".config/gh", ".kube", ".password-store", ".docker/config.json", ".claude/.credentials.json", ".pgpass", ".config/slvs"]
        .iter()
        .any(|d| p.starts_with(home.join(d)));
    (keys && !slvs_open(p, home))
        || p.starts_with("/etc/shadow")
        || p.starts_with("/etc/sudoers")
}

/// Писать сюда — только с владельцем: система, автозапуск, настройки оболочки и Claude Code.
fn protected(p: &Path, home: &Path) -> bool {
    if ["/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/sys", "/proc", "/opt", "/root", "/srv", "/var"].iter().any(|d| p.starts_with(d)) && !p.starts_with("/var/tmp") {
        return true;
    }
    if p.starts_with("/dev") && !matches!(p.to_str(), Some("/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty")) {
        return true;
    }
    [".bashrc", ".zshrc", ".profile", ".bash_profile", ".bash_login", ".zprofile", ".zshenv", ".zlogin", ".config/autostart", ".config/systemd", ".config/environment.d", ".local/bin", ".claude", ".claude.json", ".gitconfig", ".config/git"]
        .iter()
        .any(|d| p.starts_with(home.join(d)))
}

fn expand(p: &str, home: &Path) -> PathBuf {
    let p = p.trim_matches(|c| c == '"' || c == '\'');
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// Лексическая нормализация: относительный путь — от `base`, `.` и `..` схлопываются.
fn normalize(p: &Path, base: Option<&Path>) -> PathBuf {
    let joined = match base {
        Some(b) if p.is_relative() => b.join(p),
        _ => p.to_path_buf(),
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
#[path = "autonomy_tests.rs"]
mod tests;
