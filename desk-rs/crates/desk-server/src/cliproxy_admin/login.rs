//! Вход в учётку провайдера командой самого прокси (`--claude-login`, `--codex-device-login` …
//! с `--no-browser`): адрес OAuth и код устройства берутся из вывода, ход — опросом.
//! Вставленный адрес возврата (если колбэк не дошёл) уходит в stdin процесса.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use once_cell::sync::Lazy;
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_LINES: usize = 200;

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoginView {
    pub id: String,
    pub flag: String,
    pub url: Option<String>,
    pub code: Option<String>,
    /// Прокси ждёт ввода (вставить адрес возврата).
    pub prompt: Option<String>,
    pub done: bool,
    pub ok: bool,
    pub error: Option<String>,
    pub lines: Vec<String>,
}

struct Login {
    view: LoginView,
    stdin: Option<tokio::process::ChildStdin>,
    kill: Option<tokio::sync::oneshot::Sender<()>>,
}

static LOGINS: Lazy<Mutex<HashMap<String, Arc<tokio::sync::Mutex<Login>>>>> = Lazy::new(Default::default);

/// Разбор одной строки вывода.
pub fn absorb(view: &mut LoginView, line: &str) {
    static URL: Lazy<regex::Regex> = Lazy::new(|| regex::Regex::new(r"https?://[^\s<>\x22']+").unwrap());
    static CODE: Lazy<regex::Regex> = Lazy::new(|| regex::Regex::new(r"(?i)(?:device|user|verification)\s+code\s*[:：]\s*([A-Z0-9][A-Z0-9-]{3,})").unwrap());
    let l = line.trim();
    if l.is_empty() {
        return;
    }
    if view.lines.len() < MAX_LINES {
        view.lines.push(l.chars().take(400).collect());
    }
    if let Some(c) = CODE.captures(l) {
        view.code = Some(c[1].to_string());
    }
    // Первый адрес авторизации; адрес колбэка localhost не подменяет его.
    if let Some(m) = URL.find(l) {
        let u = m.as_str().trim_end_matches(['.', ',', ')']);
        let local = u.contains("://localhost") || u.contains("://127.0.0.1");
        if !local && (view.url.is_none() || l.to_lowercase().contains("device url")) {
            view.url = Some(u.to_string());
        }
    }
    let low = l.to_lowercase();
    if low.starts_with("paste ") || low.contains("press enter") {
        view.prompt = Some(l.to_string());
    }
    if low.contains("authentication successful") {
        view.ok = true;
    }
    if low.contains("authentication failed") || low.contains("login failed") {
        view.error = Some(l.to_string());
    }
}

/// Флаг входа допустим: есть в `-h` этой версии.
pub fn check_flag(flag: &str, known: &[String]) -> anyhow::Result<()> {
    if !flag.ends_with("login") || !flag.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        bail!("Плохой флаг входа: {flag}");
    }
    if !known.iter().any(|k| k == flag) {
        bail!("Эта версия CLIProxy не знает --{flag}");
    }
    Ok(())
}

pub async fn start(bin: &Path, config: Option<&Path>, flag: &str, no_browser: bool) -> anyhow::Result<LoginView> {
    let mut cmd = desk_claude::command::tokio_command(bin);
    if let Some(c) = config {
        cmd.arg("--config").arg(c);
    }
    cmd.arg(format!("--{flag}"));
    if no_browser {
        cmd.arg("--no-browser");
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    if let Some(d) = bin.parent() {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn().with_context(|| format!("не запустить {}", bin.display()))?;
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let (ktx, krx) = tokio::sync::oneshot::channel();
    let login = Arc::new(tokio::sync::Mutex::new(Login {
        view: LoginView { id: id.clone(), flag: flag.to_string(), ..Default::default() },
        stdin: child.stdin.take(),
        kill: Some(ktx),
    }));
    {
        let mut all = LOGINS.lock().unwrap();
        // Старые завершённые входы не копим.
        all.retain(|_, l| l.try_lock().map(|l| !l.view.done).unwrap_or(true));
        all.insert(id.clone(), login.clone());
    }
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as _)]
        .into_iter()
        .flatten()
    {
        let login = login.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                absorb(&mut login.lock().await.view, &l);
            }
        });
    }
    let watch = login.clone();
    tokio::spawn(async move {
        let status = tokio::select! {
            s = tokio::time::timeout(LOGIN_TIMEOUT, child.wait()) => match s {
                Ok(Ok(s)) => Ok(s),
                Ok(Err(e)) => Err(format!("{e}")),
                Err(_) => { let _ = child.kill().await; Err("не дождался входа за 15 минут".to_string()) }
            },
            _ = krx => { let _ = child.kill().await; Err("вход отменён".to_string()) }
        };
        // Дочитать хвост вывода.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut l = watch.lock().await;
        l.view.done = true;
        l.stdin = None;
        match status {
            Ok(s) if s.success() => {
                if !l.view.ok && l.view.error.is_none() {
                    l.view.ok = true;
                }
            }
            Ok(s) => {
                l.view.ok = false;
                if l.view.error.is_none() {
                    let last = l.view.lines.last().cloned().unwrap_or_default();
                    l.view.error = Some(format!("вход завершился с кодом {}{}", s.code().unwrap_or(-1), if last.is_empty() { String::new() } else { format!(": {last}") }));
                }
            }
            Err(e) => {
                l.view.ok = false;
                l.view.error = Some(e);
            }
        }
    });
    // Дать процессу напечатать адрес.
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let l = login.lock().await;
        if l.view.url.is_some() || l.view.done {
            break;
        }
    }
    view(&id).await
}

fn get(id: &str) -> anyhow::Result<Arc<tokio::sync::Mutex<Login>>> {
    LOGINS.lock().unwrap().get(id).cloned().ok_or_else(|| anyhow!("Нет такого входа"))
}

pub async fn view(id: &str) -> anyhow::Result<LoginView> {
    Ok(get(id)?.lock().await.view.clone())
}

/// Отправить строку в stdin (адрес возврата из браузера).
pub async fn input(id: &str, text: &str) -> anyhow::Result<()> {
    let l = get(id)?;
    let mut l = l.lock().await;
    let stdin = l.stdin.as_mut().ok_or_else(|| anyhow!("Вход уже завершён"))?;
    stdin.write_all(format!("{}\n", text.trim()).as_bytes()).await?;
    stdin.flush().await?;
    l.view.prompt = None;
    Ok(())
}

pub async fn cancel(id: &str) -> anyhow::Result<()> {
    let l = get(id)?;
    if let Some(k) = l.lock().await.kill.take() {
        let _ = k.send(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_oauth_and_device_output() {
        let mut v = LoginView::default();
        for l in [
            "CLIProxyAPI Version: 6.9.1, Commit: x, BuiltAt: y",
            "Visit the following URL to continue authentication:",
            "https://claude.ai/oauth/authorize?code=true&client_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback",
            "Paste the Claude callback URL (or press Enter to keep waiting): ",
        ] {
            absorb(&mut v, l);
        }
        assert!(v.url.as_deref().unwrap().starts_with("https://claude.ai/oauth/authorize?"));
        assert!(v.prompt.is_some());
        assert!(!v.ok);
        absorb(&mut v, "Claude authentication successful!");
        assert!(v.ok);

        let mut d = LoginView::default();
        for l in ["Starting Codex device authentication...", "Codex device URL: https://auth.openai.com/codex/device", "Codex device code: ABCD-1234"] {
            absorb(&mut d, l);
        }
        assert_eq!(d.url.as_deref(), Some("https://auth.openai.com/codex/device"));
        assert_eq!(d.code.as_deref(), Some("ABCD-1234"));
        let mut k = LoginView::default();
        absorb(&mut k, "User code: XY12-ZZ");
        assert_eq!(k.code.as_deref(), Some("XY12-ZZ"));
    }

    #[test]
    fn flags_are_checked() {
        let known = vec!["claude-login".to_string()];
        assert!(check_flag("claude-login", &known).is_ok());
        assert!(check_flag("codex-login", &known).is_err());
        assert!(check_flag("config", &known).is_err());
        assert!(check_flag("x;rm-login", &known).is_err());
    }

    #[tokio::test]
    async fn runs_fake_login() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("cli-proxy-api");
        std::fs::write(&bin, "#!/bin/sh\necho \"args: $*\"\necho 'Visit the following URL to continue authentication:'\necho 'https://example.com/auth?x=1'\nread line\necho \"got $line\"\necho 'Claude authentication successful!'\n").unwrap();
        super::super::core::set_mode(&bin, 0o755).unwrap();
        let v = start(&bin, Some(Path::new("/tmp/c.yaml")), "claude-login", true).await.unwrap();
        assert_eq!(v.url.as_deref(), Some("https://example.com/auth?x=1"));
        assert!(v.lines[0].contains("--config /tmp/c.yaml --claude-login --no-browser"));
        input(&v.id, "http://localhost:54545/callback?code=1").await.unwrap();
        for _ in 0..50 {
            if view(&v.id).await.unwrap().done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let v = view(&v.id).await.unwrap();
        assert!(v.done && v.ok, "{v:?}");
        assert!(v.lines.iter().any(|l| l.contains("got http://localhost:54545/callback?code=1")));
    }
}
