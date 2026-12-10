//! Мастер первого запуска: чего не хватает панели — Git, Node.js, Claude Code, CLIProxyAPI — и
//! установка недостающего одной кнопкой.
//!
//! Всё без прав администратора. Windows: Node.js — архивом в `%LOCALAPPDATA%\slvs-tools\node`, Claude Code —
//! официальным установщиком в `~\.local\bin`, Git — через winget для пользователя, CLIProxyAPI — релизом
//! с GitHub и автозапуском ключом Run. Linux и macOS: Claude Code — официальным `install.sh` в
//! `~/.local/bin` (запасной путь — npm), CLIProxyAPI — релизом с GitHub; Git на macOS — окно Apple
//! `xcode-select --install`; остальное — подсказкой (пакетный менеджер системы).
//!
//! Без Claude Code на Linux и macOS сервер при старте ставит его сам ([`auto_install_claude`]).
//! Необязательные программы (gh, uv, Node.js на Linux/macOS) только показываются: в `missing` не входят.
//!
//! Без окна — [`cli`]: `slvs.exe --setup` (установщик NSIS после копирования файлов) и
//! `slvs.exe --cliproxy-autostart` (ключ Run: поднять прокси без консольного окна и выйти).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;

use crate::app::AppState;
use crate::cliproxy_admin::core::Ctx;
use crate::cliproxy_admin::{detect, install, service};
use crate::i18n::Lang;
use desk_claude::command::{tokio_command, which};

/// Аргумент установщика: поставить недостающее и выйти.
pub const SETUP_ARG: &str = "--setup";
/// Node.js: та же ветка, что ставит install-macos.sh.
const NODE_DIST: &str = "https://nodejs.org/dist/latest-v24.x";
const CLAUDE_INSTALL_PS1: &str = "https://claude.ai/install.ps1";
const CLAUDE_INSTALL_SH: &str = "https://claude.ai/install.sh";
/// Подсказка о входе после установки Claude Code.
fn login_hint(lang: Lang) -> &'static str {
    lang.tr(
        "войдите: откройте терминал и выполните claude, либо подключите CLIProxy (Настройки → CLIProxy)",
        "sign in: open a terminal and run claude, or connect CLIProxy (Settings → CLIProxy)",
    )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub key: &'static str,
    pub label: &'static str,
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// Что сделать, если нет (или что ещё не так).
    pub hint: String,
    /// Мастер ставит сам на этой ОС (иначе — только подсказка).
    pub installable: bool,
    /// Необязательная: без неё панель работает, в `missing` не входит.
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunState {
    pub running: bool,
    pub finished: bool,
    pub ok: Option<bool>,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub os: &'static str,
    /// Мастер умеет поставить сам хоть что-то из обязательного на этой ОС.
    pub can_install: bool,
    pub tools: Vec<Tool>,
    /// Ключи недостающих обязательных программ.
    pub missing: Vec<&'static str>,
    /// Claude Code есть, но без входа: ни CLIProxy, ни учётных данных — подсказка, не помеха.
    pub login: Option<String>,
    /// Claude Code вошёл сам (подписка, учётные данные или ключ API в окружении).
    pub claude_login: bool,
    /// CLIProxy отвечает: модели идут через него, свой вход Claude Code не нужен.
    pub proxy_running: bool,
    pub run: RunState,
}

/// Как мастер обходится с программой на ОС (`std::env::consts::OS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kind {
    optional: bool,
    installable: bool,
}

fn kind(key: &str, os: &str) -> Kind {
    let windows = os == "windows";
    match key {
        // macOS: окно Apple с Command Line Tools (`xcode-select --install`), Linux — пакетный менеджер.
        "git" => Kind { optional: false, installable: windows || os == "macos" },
        // Windows: нужен для MCP на npx и ставится архивом; Linux/macOS — пакетным менеджером, по желанию.
        "node" => Kind { optional: !windows, installable: windows },
        "claude" | "cliproxy" => Kind { optional: false, installable: true },
        // gh, uv и прочие — только подсказка.
        _ => Kind { optional: true, installable: false },
    }
}

/// Недостающие обязательные.
fn missing_of(tools: &[Tool]) -> Vec<&'static str> {
    tools.iter().filter(|t| !t.found && !t.optional).map(|t| t.key).collect()
}

static RUN: Mutex<Option<RunState>> = Mutex::new(None);

fn run_state() -> RunState {
    RUN.lock().unwrap().clone().unwrap_or_default()
}

// ---------- что есть ----------

async fn version_of(program: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = tokio_command(program);
    cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    out.status.success().then(|| line.to_string())
}

fn tool(key: &'static str, label: &'static str, path: Option<PathBuf>, version: Option<String>, hint: &str) -> Tool {
    let k = kind(key, std::env::consts::OS);
    Tool {
        key,
        label,
        found: path.is_some(),
        path: path.map(|p| p.display().to_string()),
        version,
        hint: hint.to_string(),
        installable: k.installable,
        optional: k.optional,
    }
}

/// Программа из `PATH` и её версия.
async fn probe(name: &str) -> (Option<PathBuf>, Option<String>) {
    let path = which(name.as_ref());
    let version = match &path {
        Some(p) => version_of(p, &["--version"]).await,
        None => None,
    };
    (path, version)
}

/// Claude Code: то же, что ищет менеджер сессий (`CLAUDE_PATH`, `PATH`, `~/.local/bin`); устаревший
/// `CLAUDE_PATH` не мешает найти поставленный.
fn claude_path() -> Option<PathBuf> {
    which(desk_claude::manager::find_claude().as_os_str()).or_else(desk_claude::manager::search_claude)
}

/// Claude Code вошёл сам: файл учётных данных (Linux, Windows), `oauthAccount` в `.claude.json`
/// (macOS держит токен в Keychain) или ключ API в окружении.
fn claude_has_login() -> bool {
    let env_key = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    let dir = desk_claude::history::claude_config_dir();
    let home = dirs::home_dir().unwrap_or_default();
    let account = [home.join(".claude.json"), dir.join(".claude.json")]
        .iter()
        .any(|f| std::fs::read_to_string(f).is_ok_and(|s| s.contains("\"oauthAccount\"")));
    env_key || account || dir.join(".credentials.json").is_file()
}

pub async fn status(ctx: &Ctx, lang: Lang) -> Status {
    let windows = cfg!(windows);
    let (git, git_v) = probe("git").await;
    // macOS без Command Line Tools: `/usr/bin/git` — заглушка, `--version` падает. Git есть, только если ответил.
    let git = git.filter(|_| git_v.is_some());
    let (node, node_v) = probe("node").await;
    let (gh, gh_v) = probe("gh").await;
    let (uv, uv_v) = probe("uv").await;
    let claude = claude_path();
    let claude_v = match &claude {
        Some(p) => version_of(p, &["--version"]).await,
        None => None,
    };
    let d = detect::detect(ctx).await;
    let mut proxy = tool("cliproxy", "CLIProxyAPI", d.binary.clone(), d.version.clone(), "");
    proxy.hint = match (&d.binary, d.reachable, d.run_key) {
        (None, _, _) => lang
            .tr(
                "Прокси к подпискам (Claude, Codex, Gemini): ставится с GitHub, автозапуск — при входе в систему",
                "Proxy to subscriptions (Claude, Codex, Gemini): installed from GitHub, starts at login",
            )
            .into(),
        (Some(_), false, _) => lang.tr("Установлен, но не запущен — запустите в Настройки → CLIProxy", "Installed but not running — start it in Settings → CLIProxy").into(),
        (Some(_), true, Some(false)) => lang.tr("Работает; автозапуск выключен (Настройки → CLIProxy)", "Running; autostart is off (Settings → CLIProxy)").into(),
        _ => lang.tr("Работает", "Running").into(),
    };
    let git_hint = if windows {
        lang.tr("Git for Windows: нужен Claude Code (Git Bash) и доске (ветки задач)", "Git for Windows: needed by Claude Code (Git Bash) and the board (task branches)")
    } else if cfg!(target_os = "macos") {
        lang.tr(
            "Нужен доске (ветки задач) и обновлению: ставится окном Apple «Command Line Tools» (xcode-select --install)",
            "Needed by the board (task branches) and updates: installed with Apple's \"Command Line Tools\" window (xcode-select --install)",
        )
    } else {
        lang.tr(
            "Нужен доске (ветки задач) и обновлению: поставьте git пакетным менеджером системы",
            "Needed by the board (task branches) and updates: install git with your system package manager",
        )
    };
    let claude_hint = lang.tr(
        "CLI агентов панели; ставится в ~/.local/bin без прав администратора. После установки войдите один раз: claude в терминале (не нужно с CLIProxy или ключом API)",
        "CLI for the panel's agents; installs into ~/.local/bin without admin rights. After installing, sign in once: run claude in a terminal (not needed with CLIProxy or an API key)",
    );
    let node_hint = if windows {
        lang.tr("Для MCP-серверов на npx и сборки интерфейса", "For npx-based MCP servers and building the interface")
    } else {
        lang.tr(
            "Необязательно: MCP-серверы на npx и задачи JS-проектов — Node.js 22+ пакетным менеджером системы",
            "Optional: npx-based MCP servers and JS project tasks — Node.js 22+ from your system package manager",
        )
    };
    let gh_hint = lang.tr(
        "Необязательно: задачи и PR GitHub, слежение за CI — https://cli.github.com, затем gh auth login",
        "Optional: GitHub issues and PRs, CI watching — https://cli.github.com, then gh auth login",
    );
    let uv_hint = lang.tr(
        "Необязательно: проверка безопасности MCP и скиллов — после uv: uv tool install git+https://github.com/NVIDIA/skillspector.git",
        "Optional: security scan of MCP servers and skills — after uv: uv tool install git+https://github.com/NVIDIA/skillspector.git",
    );
    let reachable = d.reachable;
    let tools = vec![
        tool("git", "Git", git, git_v, git_hint),
        tool("claude", "Claude Code", claude, claude_v, claude_hint),
        proxy,
        tool("node", "Node.js", node, node_v, node_hint),
        tool("gh", "GitHub CLI", gh, gh_v, gh_hint),
        tool("uv", "uv", uv, uv_v, uv_hint),
    ];
    let missing = missing_of(&tools);
    let claude_found = tools.iter().any(|t| t.key == "claude" && t.found);
    let claude_login = claude_has_login();
    let login = (claude_found && !reachable && !claude_login).then(|| format!("{} — {}", lang.tr("Claude Code без входа", "Claude Code is not signed in"), login_hint(lang)));
    let can_install = tools.iter().any(|t| !t.optional && t.installable);
    Status { os: std::env::consts::OS, can_install, tools, missing, login, claude_login, proxy_running: reachable, run: run_state() }
}

// ---------- установка ----------

/// Куда ставится Node.js архивом.
pub fn node_dir() -> PathBuf {
    local_app_data().join("slvs-tools").join("node")
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("AppData").join("Local"))
}

/// `~\.local\bin`: туда ставит себя Claude Code.
fn local_bin() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".local").join("bin")
}

/// Папки, куда мастер ставит программы, — в начало `PATH` процесса (Windows), если они есть: панель,
/// запущенная до установки или из старого окружения Проводника, их иначе не увидит.
pub fn extend_process_path() {
    if !cfg!(windows) {
        return;
    }
    for dir in [local_bin(), node_dir()] {
        add_process_path(&dir);
    }
}

fn add_process_path(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut parts: Vec<PathBuf> = std::env::split_paths(&current).collect();
    if parts.iter().any(|p| p == dir) {
        return;
    }
    parts.insert(0, dir.to_path_buf());
    if let Ok(joined) = std::env::join_paths(parts) {
        // Windows: SetEnvironmentVariableW потокобезопасен; на других ОС сюда не попадаем.
        std::env::set_var("PATH", joined);
    }
}

/// Строка PowerShell в одинарных кавычках.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Суть ошибки PowerShell: первая непустая строка stderr («X : The term 'Y' is not recognized…») —
/// последняя там лишь `FullyQualifiedErrorId`; stderr пуст — последняя строка всего вывода.
fn ps_error<'a>(stderr: &'a str, all: &'a str) -> &'a str {
    let first = |s: &'a str| s.lines().map(str::trim).find(|l| !l.is_empty());
    first(stderr).or_else(|| all.lines().rev().map(str::trim).find(|l| !l.is_empty())).unwrap_or("")
}

async fn powershell(script: &str, timeout: Duration, lang: Lang) -> anyhow::Result<String> {
    let mut cmd = tokio_command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    // Запущенный из pwsh 7 (терминал, установщик из него) Windows PowerShell наследует его PSModulePath
    // и не грузит свои модули: Get-FileHash и др. «не найдены». Без переменной он соберёт свою.
    cmd.env_remove("PSModulePath");
    let secs = timeout.as_secs();
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| match lang {
            Lang::Ru => anyhow!("PowerShell: нет ответа за {secs} с"),
            Lang::En => anyhow!("PowerShell: no response in {secs} s"),
        })?
        .context(lang.tr("не запустить PowerShell", "could not start PowerShell"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        bail!("PowerShell: {} {:?}: {}", lang.tr("код", "exit code"), out.status.code(), ps_error(&String::from_utf8_lossy(&out.stderr), &text));
    }
    Ok(text)
}

/// Папку — в `PATH` пользователя (реестр) и процесса: новые окна и сама панель найдут программы.
async fn add_user_path(dir: &Path, lang: Lang) -> anyhow::Result<()> {
    let d = ps_quote(&dir.display().to_string());
    let script = format!(
        "$d={d}; $p=[Environment]::GetEnvironmentVariable('Path','User'); \
         if (-not (($p -split ';') -contains $d)) {{ $n = if ($p) {{ $p.TrimEnd(';') + ';' + $d }} else {{ $d }}; [Environment]::SetEnvironmentVariable('Path', $n, 'User') }}"
    );
    powershell(&script, Duration::from_secs(60), lang).await?;
    add_process_path(dir);
    Ok(())
}

/// Шаг установки удался — или передан окну, где его надо закончить самому.
enum Step {
    Done,
    /// Ждёт пользователя: что сделать.
    Pending(String),
}

/// macOS: Git — из Command Line Tools; `xcode-select --install` открывает окно Apple (без прав администратора).
async fn install_git_macos(lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<Step> {
    log(lang.tr("Git: открываю установщик Apple Command Line Tools (xcode-select --install)…", "Git: opening the Apple Command Line Tools installer (xcode-select --install)…").into());
    let mut cmd = tokio_command("xcode-select");
    cmd.arg("--install").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await.map_err(|_| anyhow!("xcode-select: {}", lang.tr("нет ответа за минуту", "no response in a minute")))??;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // Уже стоят (а git не ответил) или окно уже открыто — xcode-select сам говорит, что не так.
    if !out.status.success() {
        let last = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("");
        bail!("xcode-select: {} {:?}: {last}", lang.tr("код", "exit code"), out.status.code());
    }
    Ok(Step::Pending(
        lang.tr(
            "завершите установку в окне Apple «Command Line Tools», затем нажмите «Проверить ещё раз»",
            "finish the installation in Apple's \"Command Line Tools\" window, then press \"Check again\"",
        )
        .into(),
    ))
}

async fn install_git(lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<Step> {
    if cfg!(target_os = "macos") {
        return install_git_macos(lang, log).await;
    }
    let winget = which("winget".as_ref()).ok_or_else(|| {
        anyhow!("{}", lang.tr("нет winget — поставьте Git for Windows с https://git-scm.com/download/win", "no winget — install Git for Windows from https://git-scm.com/download/win"))
    })?;
    log(lang.tr("Git: ставлю через winget (Git.Git, для пользователя)…", "Git: installing with winget (Git.Git, per user)…").into());
    let mut cmd = tokio_command(&winget);
    cmd.args(["install", "--id", "Git.Git", "-e", "--silent", "--scope", "user", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await.map_err(|_| anyhow!("winget: {}", lang.tr("не закончил за 15 минут", "did not finish in 15 minutes")))??;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        bail!("winget: {} {:?}: {last}", lang.tr("код", "exit code"), out.status.code());
    }
    for base in [local_app_data().join("Programs").join("Git"), PathBuf::from(std::env::var("ProgramFiles").unwrap_or_default()).join("Git")] {
        add_process_path(&base.join("cmd"));
    }
    Ok(Step::Done)
}

/// Имя архива Node.js для Windows x64 из `SHASUMS256.txt` и его сумма.
pub fn node_zip(shasums: &str) -> Option<(String, String)> {
    shasums.lines().find_map(|l| {
        let (sum, name) = l.split_once(char::is_whitespace)?;
        let name = name.trim();
        (name.starts_with("node-v") && name.ends_with("-win-x64.zip")).then(|| (name.to_string(), sum.trim().to_string()))
    })
}

async fn install_node(ctx: &Ctx, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let get = |url: String| async move {
        let res = ctx
            .http
            .get(&url)
            .header("user-agent", "slvs-desk")
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .with_context(|| format!("{} {url}", lang.tr("не скачать", "could not download")))?;
        if !res.status().is_success() {
            bail!("{url}: HTTP {}", res.status().as_u16());
        }
        Ok::<_, anyhow::Error>(res.bytes().await?.to_vec())
    };
    let sums = String::from_utf8_lossy(&get(format!("{NODE_DIST}/SHASUMS256.txt")).await?).into_owned();
    let (name, want) = node_zip(&sums).ok_or_else(|| anyhow!("{}", lang.tr("на nodejs.org нет архива win-x64", "nodejs.org has no win-x64 archive")))?;
    log(match lang {
        Lang::Ru => format!("Node.js: скачиваю {name}…"),
        Lang::En => format!("Node.js: downloading {name}…"),
    });
    let zip = get(format!("{NODE_DIST}/{name}")).await?;
    let got = install::sha256_hex(&zip);
    if got != want {
        match lang {
            Lang::Ru => bail!("контрольная сумма {name} не сходится"),
            Lang::En => bail!("checksum of {name} does not match"),
        }
    }
    let dest = node_dir();
    let parent = dest.parent().ok_or_else(|| anyhow!("{} {}", lang.tr("плохой путь", "bad path"), dest.display()))?.to_path_buf();
    let staging = parent.join(".node-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let arc = staging.join(&name);
    std::fs::write(&arc, &zip)?;
    let o = ctx.run(&desk_claude::command::tar_program(), &["-xf", &arc.to_string_lossy(), "-C", &staging.to_string_lossy()], Duration::from_secs(300)).await?;
    if !o.ok() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("{}: {}", lang.tr("архив Node.js не распаковался", "the Node.js archive did not unpack"), o.reason());
    }
    let unpacked = staging.join(name.trim_end_matches(".zip"));
    if !unpacked.join("node.exe").is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("{}", lang.tr("в архиве нет node.exe", "the archive has no node.exe"));
    }
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&unpacked, &dest).with_context(|| format!("{} {}", lang.tr("не перенести Node.js в", "could not move Node.js to"), dest.display()))?;
    let _ = std::fs::remove_dir_all(&staging);
    add_user_path(&dest, lang).await?;
    Ok(())
}

/// Без управляющих последовательностей терминала (цвета install.sh).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: `ESC [ … буква`; прочее — `ESC` и один знак.
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

/// Linux, macOS: официальный `install.sh` — файлом, `bash` от пользователя; ставит в `~/.local/bin`.
async fn run_install_sh(ctx: &Ctx, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    log(match lang {
        Lang::Ru => format!("Claude Code: официальный установщик ({CLAUDE_INSTALL_SH}) в ~/.local/bin, без прав администратора…"),
        Lang::En => format!("Claude Code: official installer ({CLAUDE_INSTALL_SH}) into ~/.local/bin, without admin rights…"),
    });
    let res = ctx
        .http
        .get(CLAUDE_INSTALL_SH)
        .header("user-agent", "slvs-desk")
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .with_context(|| format!("{} {CLAUDE_INSTALL_SH}", lang.tr("не скачать", "could not download")))?;
    if !res.status().is_success() {
        bail!("{CLAUDE_INSTALL_SH}: HTTP {}", res.status().as_u16());
    }
    let body = res.bytes().await?;
    let file = std::env::temp_dir().join(format!("slvs-claude-install-{}.sh", std::process::id()));
    std::fs::write(&file, &body).with_context(|| format!("{} {}", lang.tr("не записать", "could not write"), file.display()))?;
    let mut cmd = tokio_command("bash");
    cmd.arg(&file).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await;
    let _ = std::fs::remove_file(&file);
    let out = out
        .map_err(|_| anyhow!("install.sh: {}", lang.tr("не закончил за 15 минут", "did not finish in 15 minutes")))?
        .context(lang.tr("не запустить bash", "could not start bash"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> = text.lines().map(plain).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    for l in lines.iter().skip(lines.len().saturating_sub(12)) {
        log(format!("  {l}"));
    }
    if !out.status.success() {
        bail!("install.sh: {} {:?}", lang.tr("код", "exit code"), out.status.code());
    }
    Ok(())
}

/// Запасной путь — npm (если Node.js есть). Linux, macOS: `--prefix ~/.local` — без root, в `~/.local/bin`.
async fn install_claude_npm(why: String, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let Some(npm) = which("npm".as_ref()) else {
        match lang {
            Lang::Ru => bail!("Claude Code не найден после установки ({why}); npm нет — запасной путь недоступен"),
            Lang::En => bail!("Claude Code not found after installing ({why}); no npm — the fallback is unavailable"),
        }
    };
    log(match lang {
        Lang::Ru => format!("Claude Code: установщик не помог ({why}) — ставлю через npm…"),
        Lang::En => format!("Claude Code: the installer did not help ({why}) — installing with npm…"),
    });
    let mut cmd = tokio_command(&npm);
    cmd.args(["install", "-g"]);
    if !cfg!(windows) {
        cmd.arg("--prefix").arg(dirs::home_dir().unwrap_or_default().join(".local"));
    }
    cmd.arg("@anthropic-ai/claude-code").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await.map_err(|_| anyhow!("npm: {}", lang.tr("не закончил за 15 минут", "did not finish in 15 minutes")))??;
    if out.status.success() && claude_path().is_some() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or(lang.tr("claude не найден", "claude not found"));
    bail!("npm: {} {:?}: {last}", lang.tr("код", "exit code"), out.status.code())
}

async fn install_claude(ctx: &Ctx, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<Step> {
    let not_found = || lang.tr("claude не найден", "claude not found").to_string();
    if !cfg!(windows) {
        let r = run_install_sh(ctx, lang, log).await;
        if claude_path().is_none() {
            install_claude_npm(r.err().map(|e| format!("{e:#}")).unwrap_or_else(not_found), lang, log).await?;
        }
        log(format!("Claude Code: {}", claude_path().map(|p| p.display().to_string()).unwrap_or_default()));
        return Ok(Step::Pending(format!("{} — {}", lang.tr("стоит; если ещё не входили", "installed; if you have not signed in yet"), login_hint(lang))));
    }
    log(lang.tr("Claude Code: официальный установщик (claude.ai/install.ps1)…", "Claude Code: official installer (claude.ai/install.ps1)…").into());
    // Файлом, не `irm | iex`: скрипт начинается с `param(...)`, и Invoke-Expression в Windows
    // PowerShell 5.1 падает на нём (CommandNotFoundException).
    let script = format!(
        "$f = Join-Path $env:TEMP 'slvs-claude-install.ps1'; \
         Invoke-WebRequest -UseBasicParsing -Uri {} -OutFile $f; \
         try {{ & $f; exit $LASTEXITCODE }} finally {{ Remove-Item -Force -ErrorAction SilentlyContinue $f }}",
        ps_quote(CLAUDE_INSTALL_PS1)
    );
    let r = powershell(&script, Duration::from_secs(900), lang).await;
    add_user_path(&local_bin(), lang).await?;
    if claude_path().is_none() {
        install_claude_npm(r.err().map(|e| format!("{e:#}")).unwrap_or_else(not_found), lang, log).await?;
    }
    Ok(Step::Done)
}

async fn install_cliproxy(ctx: &Ctx, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<Step> {
    let d = detect::detect(ctx).await;
    if d.binary.is_none() {
        log(lang.tr("CLIProxyAPI: скачиваю последний релиз с GitHub…", "CLIProxyAPI: downloading the latest release from GitHub…").into());
        let r = install::install(ctx, &d).await?;
        log(format!("CLIProxyAPI {} → {}", r.version, r.path.display()));
    }
    let d = detect::detect(ctx).await;
    if cfg!(windows) && d.run_key != Some(true) {
        log(format!("CLIProxyAPI: {}", service::enable(ctx, &d).await?));
    }
    if !d.reachable {
        log(format!("CLIProxyAPI: {}", service::start(ctx, &d).await?));
    }
    Ok(Step::Done)
}

/// Поставить всё обязательное, чего нет (необязательное мастер не трогает). Ошибка одного шага не
/// останавливает остальные; `Err` — если что-то не встало или не ставится на этой ОС.
pub async fn install_missing(ctx: &Ctx, lang: Lang, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    extend_process_path();
    let st = status(ctx, lang).await;
    let mut failed: Vec<&str> = Vec::new();
    for t in st.tools.iter().filter(|t| !t.optional) {
        if t.found && t.key != "cliproxy" {
            log(format!("{}: {}{}", t.label, lang.tr("есть", "present"), t.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default()));
            continue;
        }
        if !t.installable {
            log(format!("{}: {} {}", t.label, lang.tr("нет — сам не ставлю на этой ОС.", "missing — not installed automatically on this OS."), t.hint));
            failed.push(t.label);
            continue;
        }
        let r = match t.key {
            "git" => install_git(lang, log).await,
            "node" => install_node(ctx, lang, log).await.map(|()| Step::Done),
            "claude" => install_claude(ctx, lang, log).await,
            "cliproxy" => install_cliproxy(ctx, lang, log).await,
            _ => Ok(Step::Done),
        };
        match r {
            Ok(Step::Done) => log(format!("{}: {}", t.label, lang.tr("готово", "done"))),
            Ok(Step::Pending(what)) => log(format!("{}: {what}", t.label)),
            Err(e) => {
                log(format!("{}: {} — {e:#}", t.label, lang.tr("не вышло", "failed")));
                failed.push(t.label);
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("{}: {}", lang.tr("не встало", "not installed"), failed.join(", ")))
    }
}

// ---------- HTTP ----------

async fn status_route(State(desk): State<AppState>) -> Response {
    Json(status(&Ctx::from_desk(&desk), desk.config().lang).await).into_response()
}

/// Что ставит фоновый прогон.
#[derive(Clone, Copy)]
enum Job {
    /// Кнопка мастера: всё обязательное.
    Missing,
    /// Старт сервера без Claude Code (Linux, macOS).
    Claude,
}

/// Фоновая установка с журналом в [`RUN`] (его показывают плашка и Настройки → Программы); уже идёт — её состояние.
fn start_run(ctx: Ctx, lang: Lang, job: Job) -> RunState {
    {
        let mut run = RUN.lock().unwrap();
        if let Some(r) = run.as_ref().filter(|r| r.running) {
            return r.clone();
        }
        *run = Some(RunState { running: true, ..Default::default() });
    }
    // Ошибка «нет Claude Code» в чате просит подождать, пока идёт установка.
    desk_claude::manager::CLAUDE_INSTALLING.store(true, std::sync::atomic::Ordering::Relaxed);
    tokio::spawn(async move {
        let log = |line: String| {
            tracing::info!("мастер установки: {line}");
            if let Some(r) = RUN.lock().unwrap().as_mut() {
                r.lines.push(line);
            }
        };
        let res = match job {
            Job::Missing => install_missing(&ctx, lang, &log).await,
            Job::Claude => {
                log(lang.tr("Claude Code не найден — ставлю сам, без прав администратора…", "Claude Code not found — installing it myself, without admin rights…").into());
                install_claude(&ctx, lang, &log).await.map(|step| match step {
                    Step::Done => log(lang.tr("Claude Code: готово", "Claude Code: done").into()),
                    Step::Pending(what) => log(format!("Claude Code: {what}")),
                })
            }
        };
        if let Err(e) = &res {
            log(format!("{}: {e:#}", lang.tr("Итог", "Result")));
        }
        desk_claude::manager::CLAUDE_INSTALLING.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(r) = RUN.lock().unwrap().as_mut() {
            r.running = false;
            r.finished = true;
            r.ok = Some(res.is_ok());
        }
    });
    run_state()
}

/// Старт сервера (не `DESK_CLAUDE=stub`): на Linux и macOS без Claude Code — поставить его в фоне.
/// Windows ставит установщик NSIS (`--setup`) и кнопка мастера. Вызывать внутри tokio.
pub fn auto_install_claude(desk: &crate::desk::Desk) {
    if cfg!(windows) || claude_path().is_some() {
        return;
    }
    // Свой путь из конфига (`claude.executable`) — тоже Claude Code.
    if desk.config().claude.executable.as_deref().is_some_and(|p| which(p.as_ref()).is_some()) {
        return;
    }
    tracing::warn!("Claude Code не найден — ставлю в фоне (Настройки → Программы)");
    start_run(Ctx::from_desk(desk), desk.config().lang, Job::Claude);
}

async fn install_route(State(desk): State<AppState>) -> Response {
    Json(start_run(Ctx::from_desk(&desk), desk.config().lang, Job::Missing)).into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/setup", get(status_route)).route("/api/setup/install", post(install_route))
}

// ---------- без окна ----------

/// Режимы без окна: [`SETUP_ARG`], [`service::AUTOSTART_ARG`] и шаги сборки ([`crate::ext::SETUP_MODES`]). `Some(код)` — режим отработал,
/// процесс надо завершить с этим кодом; `None` — обычный запуск.
pub fn cli(args: &[String]) -> Option<i32> {
    let ext_mode = |a: &str| crate::ext::SETUP_MODES.iter().find(|(arg, _)| *arg == a).map(|(_, log)| *log);
    let mode = args.iter().skip(1).find(|a| *a == SETUP_ARG || *a == service::AUTOSTART_ARG || ext_mode(a).is_some())?.clone();
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("S.L.V.S.: {e}");
            return Some(1);
        }
    };
    extend_process_path();
    let ctx = Ctx::from_process();
    // Без панели настроек нет: язык журнала установщика — язык системы.
    let lang = crate::i18n::system_lang(&crate::config::ProcessEnv);
    let log_file = ctx.data_dir.join("logs").join(match mode.as_str() {
        SETUP_ARG => "setup.log",
        service::AUTOSTART_ARG => "cliproxy-autostart.log",
        m => ext_mode(m).unwrap_or("setup.log"),
    });
    if let Some(d) = log_file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let log = |line: String| {
        println!("{line}");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_file) {
            use std::io::Write as _;
            let _ = writeln!(f, "{} {line}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    };
    let res = rt.block_on(async {
        if ext_mode(&mode).is_some() {
            crate::ext::setup_mode(&mode, &ctx, &log).await
        } else if mode == SETUP_ARG {
            install_missing(&ctx, lang, &log).await
        } else {
            let d = detect::detect(&ctx).await;
            if d.reachable {
                return Ok(());
            }
            service::start(&ctx, &d).await.map(|m| log(format!("CLIProxyAPI: {m}")))
        }
    });
    Some(match res {
        Ok(()) => {
            log(lang.tr("Итог: всё на месте", "Result: everything is in place").into());
            0
        }
        Err(e) => {
            log(format!("{}: {e:#}", lang.tr("Итог", "Result")));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_zip_is_picked_from_shasums() {
        let sums = "aaa  node-v24.1.0-darwin-arm64.tar.gz\nbbb  node-v24.1.0-win-x64.zip\nccc  node-v24.1.0-win-x64.7z\n";
        assert_eq!(node_zip(sums), Some(("node-v24.1.0-win-x64.zip".into(), "bbb".into())));
        assert_eq!(node_zip("x  node-v24.1.0-linux-x64.tar.xz\n"), None);
    }

    #[test]
    fn required_and_optional_by_os() {
        let k = |key, os| {
            let k = kind(key, os);
            (k.optional, k.installable)
        };
        // Claude Code и CLIProxy обязательны и ставятся везде.
        for os in ["windows", "linux", "macos"] {
            assert_eq!(k("claude", os), (false, true), "{os}");
            assert_eq!(k("cliproxy", os), (false, true), "{os}");
            assert_eq!(k("gh", os), (true, false), "{os}");
            assert_eq!(k("uv", os), (true, false), "{os}");
        }
        // Git обязателен; сам — winget и окно Apple, на Linux — подсказка.
        assert_eq!(k("git", "windows"), (false, true));
        assert_eq!(k("git", "macos"), (false, true));
        assert_eq!(k("git", "linux"), (false, false));
        // Node.js: на Windows ставится, на Linux/macOS по желанию.
        assert_eq!(k("node", "windows"), (false, true));
        assert_eq!(k("node", "linux"), (true, false));
        // В missing — только недостающее обязательное.
        let t = |key: &'static str, found, optional| Tool { key, label: key, found, path: None, version: None, hint: String::new(), installable: false, optional };
        assert_eq!(missing_of(&[t("git", true, false), t("claude", false, false), t("gh", false, true)]), vec!["claude"]);
    }

    #[test]
    fn ansi_is_stripped_from_installer_output() {
        assert_eq!(plain("\u{1b}[1;32m✔\u{1b}[0m Claude Code installed\r"), "✔ Claude Code installed");
    }

    #[test]
    fn powershell_quotes() {
        assert_eq!(ps_quote(r"C:\Users\O'Neil\bin"), r"'C:\Users\O''Neil\bin'");
    }

    #[test]
    fn powershell_error_is_the_first_stderr_line() {
        let err = "\nGet-FileHash : The term 'Get-FileHash' is not recognized\n+ FullyQualifiedErrorId : CommandNotFoundException\n";
        assert_eq!(ps_error(err, err), "Get-FileHash : The term 'Get-FileHash' is not recognized");
        assert_eq!(ps_error("", "ok\nfailed: 3\n\n"), "failed: 3");
    }

    #[test]
    fn cli_ignores_normal_start() {
        assert_eq!(cli(&["slvs".into()]), None);
        assert_eq!(cli(&["slvs".into(), "--other".into()]), None);
    }

    #[test]
    fn run_key_command_quotes_exe() {
        let cmd = service::run_key_command(Path::new(r"C:\Program Files\S.L.V.S\slvs.exe"));
        assert_eq!(cmd, format!(r#""C:\Program Files\S.L.V.S\slvs.exe" {}"#, service::AUTOSTART_ARG));
    }
}
