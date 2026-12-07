//! Мастер первого запуска: чего не хватает панели — Git, Node.js, Claude Code, CLIProxyAPI — и
//! установка недостающего одной кнопкой.
//!
//! Ставит сам только на Windows (без прав администратора: Node.js — архивом в
//! `%LOCALAPPDATA%\slvs-tools\node`, Claude Code — официальным установщиком в `~\.local\bin`, Git — через
//! winget для пользователя, CLIProxyAPI — релизом с GitHub и автозапуском ключом Run). На Linux и macOS
//! это делают `install-linux.sh` / `install-macos.sh`, мастер только показывает, чего нет.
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
use desk_claude::command::{tokio_command, which};

/// Аргумент установщика: поставить недостающее и выйти.
pub const SETUP_ARG: &str = "--setup";
/// Необязательный шаг установщиков: скачать локальный голос компаньона (Piper, `companion/voice.rs`).
pub const VOICE_ARG: &str = "--install-voice";
/// Node.js: та же ветка, что ставит install-macos.sh.
const NODE_DIST: &str = "https://nodejs.org/dist/latest-v24.x";
const CLAUDE_INSTALL_PS1: &str = "https://claude.ai/install.ps1";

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
    /// Мастер умеет ставить сам (Windows).
    pub can_install: bool,
    pub tools: Vec<Tool>,
    pub missing: Vec<&'static str>,
    pub run: RunState,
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
    Tool { key, label, found: path.is_some(), path: path.map(|p| p.display().to_string()), version, hint: hint.to_string() }
}

/// Claude Code: то же, что ищет менеджер сессий (`CLAUDE_PATH`, `PATH`, `~/.local/bin`).
fn claude_path() -> Option<PathBuf> {
    let p = desk_claude::manager::find_claude();
    if p.is_file() {
        return Some(p);
    }
    which(p.as_os_str())
}

pub async fn status(ctx: &Ctx) -> Status {
    let windows = cfg!(windows);
    let git = which("git".as_ref());
    let git_v = match &git {
        Some(p) => version_of(p, &["--version"]).await,
        None => None,
    };
    let node = which("node".as_ref());
    let node_v = match &node {
        Some(p) => version_of(p, &["--version"]).await,
        None => None,
    };
    let claude = claude_path();
    let claude_v = match &claude {
        Some(p) => version_of(p, &["--version"]).await,
        None => None,
    };
    let d = detect::detect(ctx).await;
    let mut proxy = tool("cliproxy", "CLIProxyAPI", d.binary.clone(), d.version.clone(), "");
    proxy.hint = match (&d.binary, d.reachable, d.run_key) {
        (None, _, _) => "Прокси к подпискам (Claude, Codex, Gemini): ставится с GitHub, автозапуск — при входе в систему".into(),
        (Some(_), false, _) => "Установлен, но не запущен — запустите в Настройки → CLIProxy".into(),
        (Some(_), true, Some(false)) => "Работает; автозапуск выключен (Настройки → CLIProxy)".into(),
        _ => "Работает".into(),
    };
    let tools = vec![
        tool("git", "Git", git, git_v, if windows { "Git for Windows: нужен Claude Code (Git Bash) и доске (ветки задач)" } else { "Поставьте git пакетным менеджером системы" }),
        tool("node", "Node.js", node, node_v, if windows { "Для MCP-серверов на npx и сборки интерфейса" } else { "Поставьте Node.js 22+ (install-linux.sh / install-macos.sh ставят сами)" }),
        tool("claude", "Claude Code", claude, claude_v, if windows { "CLI агентов панели; после установки войдите один раз: откройте терминал, наберите claude" } else { "curl -fsSL https://claude.ai/install.sh | bash" }),
        proxy,
    ];
    let missing = tools.iter().filter(|t| !t.found).map(|t| t.key).collect();
    Status { os: std::env::consts::OS, can_install: windows, tools, missing, run: run_state() }
}

// ---------- установка (Windows) ----------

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

async fn powershell(script: &str, timeout: Duration) -> anyhow::Result<String> {
    let mut cmd = tokio_command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    // Запущенный из pwsh 7 (терминал, установщик из него) Windows PowerShell наследует его PSModulePath
    // и не грузит свои модули: Get-FileHash и др. «не найдены». Без переменной он соберёт свою.
    cmd.env_remove("PSModulePath");
    let out = tokio::time::timeout(timeout, cmd.output()).await.map_err(|_| anyhow!("PowerShell: нет ответа за {} с", timeout.as_secs()))?.context("не запустить PowerShell")?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        bail!("PowerShell: код {:?}: {}", out.status.code(), ps_error(&String::from_utf8_lossy(&out.stderr), &text));
    }
    Ok(text)
}

/// Папку — в `PATH` пользователя (реестр) и процесса: новые окна и сама панель найдут программы.
async fn add_user_path(dir: &Path) -> anyhow::Result<()> {
    let d = ps_quote(&dir.display().to_string());
    let script = format!(
        "$d={d}; $p=[Environment]::GetEnvironmentVariable('Path','User'); \
         if (-not (($p -split ';') -contains $d)) {{ $n = if ($p) {{ $p.TrimEnd(';') + ';' + $d }} else {{ $d }}; [Environment]::SetEnvironmentVariable('Path', $n, 'User') }}"
    );
    powershell(&script, Duration::from_secs(60)).await?;
    add_process_path(dir);
    Ok(())
}

async fn install_git(log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let winget = which("winget".as_ref()).ok_or_else(|| anyhow!("нет winget — поставьте Git for Windows с https://git-scm.com/download/win"))?;
    log("Git: ставлю через winget (Git.Git, для пользователя)…".into());
    let mut cmd = tokio_command(&winget);
    cmd.args(["install", "--id", "Git.Git", "-e", "--silent", "--scope", "user", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await.map_err(|_| anyhow!("winget: не закончил за 15 минут"))??;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        bail!("winget: код {:?}: {last}", out.status.code());
    }
    for base in [local_app_data().join("Programs").join("Git"), PathBuf::from(std::env::var("ProgramFiles").unwrap_or_default()).join("Git")] {
        add_process_path(&base.join("cmd"));
    }
    Ok(())
}

/// Имя архива Node.js для Windows x64 из `SHASUMS256.txt` и его сумма.
pub fn node_zip(shasums: &str) -> Option<(String, String)> {
    shasums.lines().find_map(|l| {
        let (sum, name) = l.split_once(char::is_whitespace)?;
        let name = name.trim();
        (name.starts_with("node-v") && name.ends_with("-win-x64.zip")).then(|| (name.to_string(), sum.trim().to_string()))
    })
}

async fn install_node(ctx: &Ctx, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let get = |url: String| async move {
        let res = ctx.http.get(&url).header("user-agent", "slvs-desk").timeout(Duration::from_secs(600)).send().await.with_context(|| format!("не скачать {url}"))?;
        if !res.status().is_success() {
            bail!("{url}: HTTP {}", res.status().as_u16());
        }
        Ok::<_, anyhow::Error>(res.bytes().await?.to_vec())
    };
    let sums = String::from_utf8_lossy(&get(format!("{NODE_DIST}/SHASUMS256.txt")).await?).into_owned();
    let (name, want) = node_zip(&sums).ok_or_else(|| anyhow!("на nodejs.org нет архива win-x64"))?;
    log(format!("Node.js: скачиваю {name}…"));
    let zip = get(format!("{NODE_DIST}/{name}")).await?;
    let got = install::sha256_hex(&zip);
    if got != want {
        bail!("контрольная сумма {name} не сходится");
    }
    let dest = node_dir();
    let parent = dest.parent().ok_or_else(|| anyhow!("плохой путь {}", dest.display()))?.to_path_buf();
    let staging = parent.join(".node-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let arc = staging.join(&name);
    std::fs::write(&arc, &zip)?;
    let o = ctx.run(&desk_claude::command::tar_program(), &["-xf", &arc.to_string_lossy(), "-C", &staging.to_string_lossy()], Duration::from_secs(300)).await?;
    if !o.ok() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("архив Node.js не распаковался: {}", o.reason());
    }
    let unpacked = staging.join(name.trim_end_matches(".zip"));
    if !unpacked.join("node.exe").is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("в архиве нет node.exe");
    }
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&unpacked, &dest).with_context(|| format!("не перенести Node.js в {}", dest.display()))?;
    let _ = std::fs::remove_dir_all(&staging);
    add_user_path(&dest).await?;
    Ok(())
}

async fn install_claude(log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    log("Claude Code: официальный установщик (claude.ai/install.ps1)…".into());
    // Файлом, не `irm | iex`: скрипт начинается с `param(...)`, и Invoke-Expression в Windows
    // PowerShell 5.1 падает на нём (CommandNotFoundException).
    let script = format!(
        "$f = Join-Path $env:TEMP 'slvs-claude-install.ps1'; \
         Invoke-WebRequest -UseBasicParsing -Uri {} -OutFile $f; \
         try {{ & $f; exit $LASTEXITCODE }} finally {{ Remove-Item -Force -ErrorAction SilentlyContinue $f }}",
        ps_quote(CLAUDE_INSTALL_PS1)
    );
    let r = powershell(&script, Duration::from_secs(900)).await;
    add_user_path(&local_bin()).await?;
    if claude_path().is_some() {
        return Ok(());
    }
    // Запасной путь — npm (если Node.js уже есть).
    if let Some(npm) = which("npm".as_ref()) {
        log(format!("Claude Code: установщик не помог ({}) — ставлю через npm…", r.err().map(|e| format!("{e:#}")).unwrap_or_else(|| "claude не найден".into())));
        let mut cmd = tokio_command(&npm);
        cmd.args(["install", "-g", "@anthropic-ai/claude-code"]).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(900), cmd.output()).await.map_err(|_| anyhow!("npm: не закончил за 15 минут"))??;
        if out.status.success() && claude_path().is_some() {
            return Ok(());
        }
    }
    bail!("Claude Code не найден после установки")
}

async fn install_cliproxy(ctx: &Ctx, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let d = detect::detect(ctx).await;
    if d.binary.is_none() {
        log("CLIProxyAPI: скачиваю последний релиз с GitHub…".into());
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
    Ok(())
}

/// Поставить всё, чего нет. Ошибка одного шага не останавливает остальные; `Err` — если что-то не встало.
pub async fn install_missing(ctx: &Ctx, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    if !cfg!(windows) {
        bail!("Мастер ставит программы сам только на Windows: на Linux и macOS их ставит install-linux.sh / install-macos.sh");
    }
    extend_process_path();
    let st = status(ctx).await;
    let mut failed: Vec<&str> = Vec::new();
    for t in &st.tools {
        if t.found && t.key != "cliproxy" {
            log(format!("{}: есть{}", t.label, t.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default()));
            continue;
        }
        let r = match t.key {
            "git" => install_git(log).await,
            "node" => install_node(ctx, log).await,
            "claude" => install_claude(log).await,
            "cliproxy" => install_cliproxy(ctx, log).await,
            _ => Ok(()),
        };
        match r {
            Ok(()) => log(format!("{}: готово", t.label)),
            Err(e) => {
                log(format!("{}: не вышло — {e:#}", t.label));
                failed.push(t.label);
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("не встало: {}", failed.join(", ")))
    }
}

// ---------- HTTP ----------

async fn status_route(State(desk): State<AppState>) -> Response {
    Json(status(&Ctx::from_desk(&desk)).await).into_response()
}

async fn install_route(State(desk): State<AppState>) -> Response {
    {
        let mut run = RUN.lock().unwrap();
        if let Some(r) = run.as_ref().filter(|r| r.running) {
            return Json(r.clone()).into_response();
        }
        *run = Some(RunState { running: true, ..Default::default() });
    }
    let ctx = Ctx::from_desk(&desk);
    tokio::spawn(async move {
        let log = |line: String| {
            tracing::info!("мастер установки: {line}");
            if let Some(r) = RUN.lock().unwrap().as_mut() {
                r.lines.push(line);
            }
        };
        let res = install_missing(&ctx, &log).await;
        if let Err(e) = &res {
            log(format!("Итог: {e:#}"));
        }
        if let Some(r) = RUN.lock().unwrap().as_mut() {
            r.running = false;
            r.finished = true;
            r.ok = Some(res.is_ok());
        }
    });
    Json(run_state()).into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/setup", get(status_route)).route("/api/setup/install", post(install_route))
}

// ---------- без окна ----------

/// Режимы без окна: [`SETUP_ARG`], [`VOICE_ARG`] и [`service::AUTOSTART_ARG`]. `Some(код)` — режим отработал,
/// процесс надо завершить с этим кодом; `None` — обычный запуск.
pub fn cli(args: &[String]) -> Option<i32> {
    let mode = args.iter().skip(1).find(|a| *a == SETUP_ARG || *a == VOICE_ARG || *a == service::AUTOSTART_ARG)?.clone();
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("S.L.V.S.: {e}");
            return Some(1);
        }
    };
    extend_process_path();
    let ctx = Ctx::from_process();
    let log_file = ctx.data_dir.join("logs").join(match mode.as_str() {
        SETUP_ARG => "setup.log",
        VOICE_ARG => "voice-install.log",
        _ => "cliproxy-autostart.log",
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
        if mode == VOICE_ARG {
            crate::companion::voice::install(&crate::config::ProcessEnv, &ctx.data_dir, &ctx.http, &log).await.map(|_| ())
        } else if mode == SETUP_ARG {
            install_missing(&ctx, &log).await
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
            log("Итог: всё на месте".into());
            0
        }
        Err(e) => {
            log(format!("Итог: {e:#}"));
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
