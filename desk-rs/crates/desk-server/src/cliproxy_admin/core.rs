//! Общее для вкладки «CLIProxy»: где что лежит, запуск команд с таймаутом, состояние панели
//! (`DATA_DIR/cliproxy-admin.json`) и `keys.env`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Репозиторий релизов CLIProxyAPI (MIT). Скачивание — только отсюда.
pub const UPSTREAM_REPO: &str = "router-for-me/CLIProxyAPI";
pub const BINARY: &str = if cfg!(windows) { "cli-proxy-api.exe" } else { "cli-proxy-api" };
/// Юнит, который создаёт панель (чужие юниты не трогаем).
pub const OUR_UNIT: &str = "slvs-cliproxy.service";
pub const UNIT_MARK: &str = "# Создано S.L.V.S.";
/// Метка LaunchAgent прокси на macOS (plist `~/Library/LaunchAgents/<метка>.plist`).
pub const LAUNCHD_LABEL: &str = "local.slvs.cliproxy";
const STATE_FILE: &str = "cliproxy-admin.json";

#[derive(Debug, Clone, Default)]
pub struct CmdOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOut {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
    pub fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
    /// Короткая причина для ошибки: последняя непустая строка вывода.
    pub fn reason(&self) -> String {
        let all = self.all();
        let last = all.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        format!("код {}{}{}", self.code.map(|c| c.to_string()).unwrap_or_else(|| "—".into()), if last.is_empty() { "" } else { ": " }, last)
    }
}

/// Запуск внешних команд (systemctl, journalctl, tar, сам прокси). В тестах — подделка.
#[async_trait]
pub trait Runner: Send + Sync {
    async fn run(&self, program: &str, args: &[String], timeout: Duration) -> anyhow::Result<CmdOut>;
}

pub struct RealRunner;

#[async_trait]
impl Runner for RealRunner {
    async fn run(&self, program: &str, args: &[String], timeout: Duration) -> anyhow::Result<CmdOut> {
        let mut cmd = desk_claude::command::tokio_command(program);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let name = Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| program.into());
        let out = tokio::time::timeout(timeout, cmd.output())
            .await
            .map_err(|_| anyhow!("{name}: нет ответа за {} с", timeout.as_secs()))?
            .with_context(|| format!("не запустить {name}"))?;
        Ok(CmdOut {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Окружение модуля: пути и инструменты (в тестах — временные папки и подделки).
#[derive(Clone)]
pub struct Ctx {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub keys_file: PathBuf,
    /// Папки поиска программы (PATH процесса и входной оболочки).
    pub path_dirs: Vec<PathBuf>,
    /// `/proc` (поиск запущенного прокси).
    pub proc_root: PathBuf,
    pub runner: Arc<dyn Runner>,
    pub http: reqwest::Client,
    /// `https://api.github.com/repos/<UPSTREAM_REPO>`.
    pub github_api: String,
    /// Разрешённое начало адресов скачивания.
    pub download_prefix: String,
    /// Сколько ждать, что прокси открыл порт после запуска.
    pub ready_timeout: Duration,
    /// Ключи из окружения процесса перекрывают `keys.env` (только «задан ли», без значения).
    pub env_keys: HashMap<String, bool>,
    /// Ключи CLIProxy, которые видит остальная панель (входная оболочка, `DATA_DIR/keys.env`), — если
    /// их нет ни в окружении процесса, ни в [`Ctx::keys_file`]. Без них список моделей ключ
    /// управления находил, а «Подключить» BotHub — нет.
    pub fallback_keys: HashMap<String, String>,
    /// Ключи CLIProxy из окружения процесса панели (снимок при сборке; в тестах — пусто).
    pub process_keys: HashMap<String, String>,
    /// Прокси держит launchd (LaunchAgent, macOS): переживает выход из приложения и сам
    /// поднимается после падения. В тестах включается на подделке `launchctl` и на Linux.
    pub launchd: bool,
}

impl Ctx {
    pub fn from_desk(desk: &crate::desk::Desk) -> Ctx {
        Ctx::build(&*desk.env, desk.paths.data_dir.clone(), desk.http.clone())
    }

    /// Без панели: установщик Windows (`slvs.exe --setup`) и автозапуск прокси (`--cliproxy-autostart`).
    pub fn from_process() -> Ctx {
        let env = crate::config::ProcessEnv;
        Ctx::build(&env, crate::config::data_dir(&env), reqwest::Client::new())
    }

    fn build(env: &dyn crate::config::Env, data_dir: PathBuf, http: reqwest::Client) -> Ctx {
        let mut path_dirs: Vec<PathBuf> = Vec::new();
        for p in [env.var("PATH"), env.login_path()].into_iter().flatten() {
            path_dirs.extend(std::env::split_paths(&p));
        }
        let env_keys = [CLIENT_KEY, MANAGEMENT_KEY]
            .iter()
            .map(|k| (k.to_string(), std::env::var(k).is_ok_and(|v| !v.is_empty())))
            .collect();
        let fallback_keys = [CLIENT_KEY, MANAGEMENT_KEY, BASE_URL].iter().filter_map(|k| Some((k.to_string(), env.var(k).filter(|v| !v.is_empty())?))).collect();
        let process_keys = [CLIENT_KEY, MANAGEMENT_KEY].iter().filter_map(|k| Some((k.to_string(), std::env::var(k).ok().filter(|v| !v.is_empty())?))).collect();
        Ctx {
            home: env.home(),
            data_dir,
            keys_file: crate::cliproxy::keys_file(env),
            path_dirs,
            proc_root: PathBuf::from("/proc"),
            runner: Arc::new(RealRunner),
            http,
            github_api: format!("https://api.github.com/repos/{UPSTREAM_REPO}"),
            download_prefix: format!("https://github.com/{UPSTREAM_REPO}/releases/download/"),
            ready_timeout: Duration::from_secs(15),
            env_keys,
            fallback_keys,
            process_keys,
            launchd: cfg!(target_os = "macos"),
        }
    }

    /// Папка установки панели по умолчанию.
    pub fn install_dir(&self) -> PathBuf {
        if cfg!(windows) {
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| self.home.join("AppData").join("Local"));
            return local.join("slvs").join("cliproxy");
        }
        self.home.join(".local/share/slvs/cliproxy")
    }

    pub fn user_unit_dir(&self) -> PathBuf {
        self.home.join(".config/systemd/user")
    }

    /// `~/Library/LaunchAgents`: plist отсюда launchd загружает при входе (автозапуск).
    pub fn launch_agents_dir(&self) -> PathBuf {
        self.home.join("Library/LaunchAgents")
    }

    /// Где лежит plist LaunchAgent: в `~/Library/LaunchAgents` (автозапуск при входе) или в
    /// `DATA_DIR/launchd` (автозапуск выключен; задание загружается панелью до выхода из системы).
    pub fn launch_agent_path(&self, autostart: bool) -> PathBuf {
        let dir = if autostart { self.launch_agents_dir() } else { self.data_dir.join("launchd") };
        dir.join(format!("{LAUNCHD_LABEL}.plist"))
    }

    pub fn supervised_log(&self) -> PathBuf {
        self.data_dir.join("logs").join("cliproxy.log")
    }

    pub async fn run(&self, program: &str, args: &[&str], timeout: Duration) -> anyhow::Result<CmdOut> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        self.runner.run(program, &args, timeout).await
    }

    pub fn expand(&self, p: &str) -> PathBuf {
        match p.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if p == "~" => self.home.clone(),
            None => PathBuf::from(p),
        }
    }
}

/// Что панель запомнила о CLIProxy: выбранный юнит, свой процесс, путь установки.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AdminState {
    /// Юнит, которым панель управляет (свой или принятый юнит владельца).
    #[serde(default)]
    pub unit: Option<String>,
    /// Процесс, который панель запустила сама (без systemd).
    #[serde(default)]
    pub supervised_pid: Option<u32>,
    #[serde(default)]
    pub binary: Option<PathBuf>,
    #[serde(default)]
    pub config: Option<PathBuf>,
    /// Владелец остановил прокси кнопкой «Остановить»: сторож его не поднимает до «Запустить».
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped_by_user: bool,
    /// macOS: автозапуск LaunchAgent выключен (plist лежит в `DATA_DIR/launchd`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autostart_off: bool,
}

impl AdminState {
    pub fn load(ctx: &Ctx) -> AdminState {
        std::fs::read_to_string(ctx.data_dir.join(STATE_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, ctx: &Ctx) -> anyhow::Result<()> {
        crate::util::write_json_pretty(&ctx.data_dir.join(STATE_FILE), self)
    }
}

// ---------- keys.env ----------

pub const CLIENT_KEY: &str = "CLIPROXY_CLIENT_KEY";
pub const MANAGEMENT_KEY: &str = "CLIPROXY_MANAGEMENT_KEY";
/// Адрес CLIProxy для остальной панели (список моделей, сессии Claude, доска): без него —
/// `http://127.0.0.1:8317` (`crate::cliproxy::cliproxy_target`).
pub const BASE_URL: &str = "CLIPROXY_BASE_URL";
const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8317";

/// Куда ходит остальная панель: `CLIPROXY_BASE_URL` её окружения или `keys.env`, иначе 8317.
pub fn panel_base_url(ctx: &Ctx) -> String {
    ctx.fallback_keys.get(BASE_URL).cloned().or_else(|| read_keys(ctx).get(BASE_URL).cloned().filter(|v| !v.is_empty())).unwrap_or_else(|| DEFAULT_BASE_URL.into()).trim_end_matches('/').to_string()
}

/// CLIProxy слушает не там, куда ходит панель (порт в `config.yaml` поменяли или 8317 был занят):
/// список моделей и сессии Claude стучались бы в пустой порт. Адрес, на котором прокси отвечает,
/// записывается в `keys.env` как `CLIPROXY_BASE_URL`. `Some(было)` — адрес исправлен.
pub fn align_base_url(ctx: &Ctx, d: &super::detect::Detected) -> anyhow::Result<Option<String>> {
    let panel = panel_base_url(ctx);
    if !d.reachable || !d.config_exists || d.base_url.is_empty() || panel == d.base_url {
        return Ok(None);
    }
    write_key(ctx, BASE_URL, &d.base_url)?;
    tracing::info!("CLIProxy: панель ходила на {panel}, прокси слушает {} — адрес записан в keys.env", d.base_url);
    Ok(Some(panel))
}

pub fn read_keys(ctx: &Ctx) -> HashMap<String, String> {
    std::fs::read_to_string(&ctx.keys_file).map(|t| crate::cliproxy::parse_env_file(&t)).unwrap_or_default()
}

/// Задать `NAME=value` в `keys.env`, остальные строки и комментарии — как были. Файл — 0600.
pub fn write_key(ctx: &Ctx, name: &str, value: &str) -> anyhow::Result<()> {
    if value.is_empty() || value.contains(['\n', '\r', '\'', '"', ' ']) {
        anyhow::bail!("Ключ — одна строка без пробелов и кавычек");
    }
    let path = &ctx.keys_file;
    let old = std::fs::read_to_string(path).unwrap_or_default();
    // BOM и CRLF Блокнота: строки сравниваются без них, файл пишется заново с `\n`.
    let old = old.strip_prefix('\u{feff}').unwrap_or(&old).to_string();
    let mut found = false;
    let mut lines: Vec<String> = old
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix("export ").unwrap_or(t);
            if t.split('=').next().map(str::trim) == Some(name) && !l.trim_start().starts_with('#') {
                found = true;
                format!("{name}={value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{name}={value}"));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    if let Some(dir) = path.parent() {
        if !dir.exists() {
            std::fs::create_dir_all(dir)?;
            set_mode(dir, 0o700)?;
        }
    }
    crate::util::write_atomic_private(path, text).with_context(|| format!("не записать {}", path.display()))
}

#[cfg(unix)]
pub fn set_mode(p: &Path, mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).with_context(|| format!("chmod {}", p.display()))
}

#[cfg(not(unix))]
pub fn set_mode(_: &Path, _: u32) -> anyhow::Result<()> {
    Ok(())
}

/// Новый ключ: 32 случайных байта, base64url.
pub fn generate_key(prefix: &str) -> String {
    use base64::Engine;
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    format!("{prefix}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

/// Скрыть известные ключи в тексте (журналы, ошибки).
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 6) {
        out = out.replace(s.as_str(), "•••");
    }
    out
}

/// Ключи, которые нельзя показывать: из `keys.env`, окружения и конфига прокси.
pub fn secrets(ctx: &Ctx, config_text: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = read_keys(ctx).into_iter().filter(|(k, _)| k.contains("KEY") || k.contains("TOKEN")).map(|(_, v)| v).collect();
    for k in [CLIENT_KEY, MANAGEMENT_KEY] {
        if let Ok(v) = std::env::var(k) {
            out.push(v);
        }
    }
    if let Some(t) = config_text {
        // Всё, что похоже на ключ в конфиге: значения `api-key`, `secret-key`, элементы `api-keys`.
        let re = regex::Regex::new(r#"(?m)(?:api-key|secret-key|token)\s*:\s*["']?([^"'\s#]+)|^\s*-\s*["']?([A-Za-z0-9_\-\.]{12,})["']?\s*$"#).unwrap();
        for c in re.captures_iter(t) {
            if let Some(m) = c.get(1).or(c.get(2)) {
                out.push(m.as_str().to_string());
            }
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out.dedup();
    out
}
