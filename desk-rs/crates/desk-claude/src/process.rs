//! Процесс `claude` и транспорт stream-json: запись строк в stdin, чтение stdout,
//! сопоставление `control_response` с исходящими `control_request`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

use crate::protocol::{control_request, CliMessage, ControlCancelRequest, ControlRequestEnvelope};
use crate::session_log::{clip, SessionLog, MAX_FIELD};

const STDERR_TAIL: usize = 4000;
/// Сколько ждать ответа CLI на свой управляющий запрос.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(60);
/// Сколько ждать выхода после закрытия stdin, прежде чем убить процесс.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct SpawnOptions {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Полное окружение процесса (родительское не наследуется).
    pub env: Vec<(String, String)>,
    /// Журнал сессии: строки stdout кратко, stderr и выход — целиком.
    pub log: Arc<SessionLog>,
    /// Пределы ресурсов (`cgroup.rs`): своя cgroup на Linux.
    pub limits: Option<crate::cgroup::ScopeLimits>,
}

/// Программа и аргументы с пределами `opts.limits` и чем их держать после запуска (`cgroup.rs`).
fn launch_argv(opts: &mut SpawnOptions) -> (std::ffi::OsString, Vec<std::ffi::OsString>, Option<crate::cgroup::Wrap>) {
    use crate::cgroup::{self, Wrap};
    let Some(l) = &opts.limits else { return (opts.executable.clone().into_os_string(), opts.args.iter().map(Into::into).collect(), None) };
    let wrap = cgroup::detect();
    let (program, args) = cgroup::wrap_argv(wrap, l, &opts.executable, &opts.args);
    let mem = format!("память агента {} МиБ, всех агентов {} МиБ (0 — без предела)", l.memory_max_mb, l.total_memory_max_mb);
    match wrap {
        Wrap::Scope => {
            for k in cgroup::USER_BUS_VARS {
                if let (false, Ok(v)) = (opts.env.iter().any(|(n, _)| n == k), std::env::var(k)) {
                    opts.env.push((k.into(), v));
                }
            }
            let props = cgroup::slice_props(l);
            // Свойства среза — до первого scope и при смене настроек (drop-in в /run, держится и на неактивном срезе).
            static APPLIED: Mutex<Vec<String>> = Mutex::new(Vec::new());
            let mut applied = APPLIED.lock().unwrap();
            if !props.is_empty() && *applied != props {
                let ok = crate::command::std_command("systemctl")
                    .args(["--user", "set-property", "--runtime", cgroup::SLICE])
                    .args(&props)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    *applied = props.clone();
                } else {
                    opts.log.write("spawn", &format!("срез {}: systemctl --user set-property не удался", cgroup::SLICE));
                }
            }
            drop(applied);
            let shown: Vec<String> = args.iter().take_while(|a| *a != "--").map(|a| a.to_string_lossy().into_owned()).collect();
            opts.log.write("spawn", &format!("своя cgroup: systemd-run {}; срез {}: {}", shown.join(" "), cgroup::SLICE, props.join(" ")));
        }
        Wrap::Nice { ionice } => opts.log.write("spawn", &format!("пределы: nice -n 10{}, сторож памяти: {mem}", if ionice { ", ionice -c 2 -n 7" } else { "" })),
        Wrap::Plain if cfg!(windows) => opts.log.write("spawn", &format!("пределы: Job Object, приоритет ниже обычного, {mem}")),
        Wrap::Plain => opts.log.write("spawn", &format!("пределы: без nice, сторож памяти: {mem}")),
    }
    (program, args, Some(wrap))
}

/// После запуска: Job Object (Windows) или сторож памяти; держатель живёт, пока жив `CliProcess`.
fn hold_limits(opts: &SpawnOptions, wrap: Option<crate::cgroup::Wrap>, pid: Option<u32>) -> Option<Box<dyn std::any::Any + Send + Sync>> {
    let (Some(l), Some(wrap), Some(pid)) = (&opts.limits, wrap, pid) else { return None };
    #[cfg(windows)]
    let held: Option<Box<dyn std::any::Any + Send + Sync>> = match crate::job::attach(pid, l.memory_max_mb, l.total_memory_max_mb) {
        Ok(job) => Some(Box::new(job)),
        Err(e) => {
            opts.log.write("spawn", &format!("Job Object не создан: {e}"));
            None
        }
    };
    #[cfg(not(windows))]
    let held = None;
    if wrap.needs_watchdog() {
        crate::watchdog::register(pid, l.memory_max_mb, l.total_memory_max_mb, opts.log.clone());
    }
    held
}

/// Чем закончился процесс.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    /// Сигнал (unix), если процесс убит.
    pub signal: Option<i32>,
    /// Хвост stderr.
    pub stderr: String,
    /// Закрыт панелью (close), а не сам.
    pub closed_by_us: bool,
    /// Остановлен сторожем памяти панели (`watchdog.rs`): почему.
    pub reason: Option<String>,
}

impl ExitInfo {
    /// Ошибка выхода, как у SDK: «Claude Code process exited with code N».
    pub fn error(&self) -> Option<String> {
        if self.closed_by_us {
            return None;
        }
        if let Some(r) = &self.reason {
            return Some(r.clone());
        }
        match (self.code, self.signal) {
            (Some(0), _) => None,
            (Some(code), _) => Some(format!("Claude Code process exited with code {code}")),
            (None, Some(sig)) => Some(format!("Claude Code process terminated by signal {sig}")),
            (None, None) => None,
        }
    }
}

/// Что приходит из процесса для сессии.
#[derive(Debug)]
pub enum Incoming {
    Message(Box<CliMessage>),
    ControlRequest(ControlRequestEnvelope),
    Cancel(ControlCancelRequest),
    /// Строка, которую не удалось разобрать (лог, мусор).
    Unparsed(String),
    /// Строка stderr (без перевода строки).
    Stderr(String),
    Exited(ExitInfo),
}

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

enum WriterCmd {
    /// Строка с `\n` и её сводка для журнала (собрана из `Value` до сериализации).
    Line { line: String, summary: String },
    Close,
}

/// Запущенный `claude`.
pub struct CliProcess {
    writer: mpsc::UnboundedSender<WriterCmd>,
    pending: PendingMap,
    kill: Mutex<Option<oneshot::Sender<()>>>,
    pid: Option<u32>,
    log: Arc<SessionLog>,
    /// Job Object агента (Windows): закрытие убивает дерево процессов.
    _limits: Option<Box<dyn std::any::Any + Send + Sync>>,
}

fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

impl CliProcess {
    /// Запускает процесс; события идут в возвращённый канал до `Incoming::Exited` включительно.
    pub fn spawn(mut opts: SpawnOptions) -> anyhow::Result<(CliProcess, mpsc::UnboundedReceiver<Incoming>)> {
        let (program, args, wrap) = launch_argv(&mut opts);
        let mut cmd = crate::command::tokio_command(&program);
        cmd.args(&args)
            .current_dir(&opts.cwd)
            .env_clear()
            .envs(opts.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child: Child = cmd
            .spawn()
            .with_context(|| format!("Не запустить Claude Code ({})", opts.executable.display()))?;
        let pid = child.id();
        let limits_guard = hold_limits(&opts, wrap, pid);
        let mut stdin = child.stdin.take().context("нет stdin")?;
        let stdout = child.stdout.take().context("нет stdout")?;
        let mut stderr = child.stderr.take().context("нет stderr")?;

        let (tx, rx) = mpsc::unbounded_channel::<Incoming>();
        let pending: PendingMap = Arc::default();
        let stderr_tail: Arc<Mutex<String>> = Arc::default();
        let closed_by_us = Arc::new(std::sync::atomic::AtomicBool::new(false));

        // stdin
        let (wtx, mut wrx) = mpsc::unbounded_channel::<WriterCmd>();
        let log = opts.log.clone();
        tokio::spawn(async move {
            while let Some(cmd) = wrx.recv().await {
                match cmd {
                    WriterCmd::Line { line, summary } => {
                        log.write("stdin", &summary);
                        if let Err(e) = stdin.write_all(line.as_bytes()).await {
                            tracing::debug!("stdin claude закрыт: {e}");
                            log.write("stdin", &format!("не записано: {e}"));
                            break;
                        }
                        let _ = stdin.flush().await;
                    }
                    WriterCmd::Close => break,
                }
            }
            let _ = stdin.shutdown().await;
        });

        // stderr: хвост для ошибки выхода, построчно — в журнал и сессии.
        let tail = stderr_tail.clone();
        let err_tx = tx.clone();
        let log = opts.log.clone();
        let stderr_done = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            let mut pending = String::new();
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        {
                            let mut t = tail.lock().unwrap();
                            t.push_str(&chunk);
                            if t.len() > 2 * STDERR_TAIL {
                                let mut cut = t.len() - STDERR_TAIL;
                                while !t.is_char_boundary(cut) {
                                    cut += 1;
                                }
                                *t = t[cut..].to_string();
                            }
                        }
                        pending.push_str(&chunk);
                        while let Some(nl) = pending.find('\n') {
                            let line: String = pending.drain(..=nl).collect();
                            let line = line.trim_end().to_string();
                            if !line.is_empty() {
                                log.write("stderr", &line);
                                let _ = err_tx.send(Incoming::Stderr(line));
                            }
                        }
                        if pending.len() > MAX_FIELD {
                            log.write("stderr", &pending);
                            let _ = err_tx.send(Incoming::Stderr(std::mem::take(&mut pending)));
                        }
                    }
                }
            }
            let rest = pending.trim_end().to_string();
            if !rest.is_empty() {
                log.write("stderr", &rest);
                let _ = err_tx.send(Incoming::Stderr(rest));
            }
        });

        // ожидание выхода и убийство по просьбе
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let (exit_tx, exit_rx) = oneshot::channel::<std::io::Result<std::process::ExitStatus>>();
        let closed = closed_by_us.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s,
                _ = kill_rx => {
                    closed.store(true, std::sync::atomic::Ordering::SeqCst);
                    match tokio::time::timeout(CLOSE_GRACE, child.wait()).await {
                        Ok(s) => s,
                        Err(_) => {
                            let _ = child.start_kill();
                            child.wait().await
                        }
                    }
                }
            };
            let _ = exit_tx.send(status);
        });

        // stdout
        let pend = pending.clone();
        let tail = stderr_tail;
        let log = opts.log.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                // Один разбор: из дерева берутся и шапка для журнала, и само сообщение.
                let parsed = serde_json::from_str::<Value>(line);
                let head = parsed.as_ref().ok().and_then(|v| Head::deserialize(v).ok()).unwrap_or_default();
                log_stdout(&log, line, &head);
                let incoming = match parsed.and_then(CliMessage::from_value) {
                    Ok(CliMessage::ControlResponse(r)) => {
                        let body = r.response;
                        if let Some(waiter) = pend.lock().unwrap().remove(&body.request_id) {
                            let result = if body.subtype == "success" {
                                Ok(body.response.unwrap_or(Value::Null))
                            } else {
                                Err(body.error.unwrap_or_else(|| body.subtype.clone()))
                            };
                            let _ = waiter.send(result);
                        }
                        continue;
                    }
                    Ok(CliMessage::ControlRequest(r)) => Incoming::ControlRequest(r),
                    Ok(CliMessage::ControlCancelRequest(c)) => Incoming::Cancel(c),
                    Ok(CliMessage::Other) => continue,
                    Ok(m) => Incoming::Message(Box::new(m)),
                    Err(e) => {
                        tracing::debug!("строка claude не разобрана ({e}): {}", &line[..line.len().min(200)]);
                        Incoming::Unparsed(line.to_string())
                    }
                };
                if tx.send(incoming).is_err() {
                    break;
                }
            }
            let status = exit_rx.await.ok().and_then(Result::ok);
            let _ = stderr_done.await;
            for (_, waiter) in pend.lock().unwrap().drain() {
                let _ = waiter.send(Err("Claude Code завершился".into()));
            }
            let info = ExitInfo {
                code: status.as_ref().and_then(|s| s.code()),
                signal: status.as_ref().and_then(exit_signal),
                stderr: tail.lock().unwrap().clone(),
                closed_by_us: closed_by_us.load(std::sync::atomic::Ordering::SeqCst),
                reason: pid.and_then(crate::watchdog::unregister),
            };
            log.write(
                "exit",
                &format!("код {:?}, сигнал {:?}, закрыт панелью: {}{}", info.code, info.signal, info.closed_by_us, info.reason.as_deref().map(|r| format!(", {r}")).unwrap_or_default()),
            );
            let _ = tx.send(Incoming::Exited(info));
        });

        Ok((CliProcess { writer: wtx, pending, kill: Mutex::new(Some(kill_tx)), pid, log: opts.log, _limits: limits_guard }, rx))
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Журнал сессии этого процесса.
    pub fn log(&self) -> &Arc<SessionLog> {
        &self.log
    }

    /// Пишет одно JSON-сообщение строкой.
    pub fn write(&self, value: &Value) -> anyhow::Result<()> {
        let mut line = serde_json::to_string(value)?;
        line.push('\n');
        let summary = summarize_stdin(value, line.len());
        self.writer.send(WriterCmd::Line { line, summary }).map_err(|_| anyhow!("Сессия закрыта"))
    }

    /// Управляющий запрос; ответ — `response` из `control_response` или текст ошибки CLI.
    pub async fn request(&self, request: Value) -> anyhow::Result<Value> {
        self.start_request(request)?.wait().await
    }

    /// Пишет управляющий запрос сразу (порядок строк в stdin сохраняется), ответ ждать потом.
    pub fn start_request(&self, request: Value) -> anyhow::Result<PendingResponse> {
        let id = uuid::Uuid::new_v4().simple().to_string()[..13].to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("").to_string();
        if let Err(e) = self.write(&control_request(&id, request)) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok(PendingResponse { id, subtype, rx, pending: self.pending.clone() })
    }

    /// Закрывает stdin; если процесс не вышел сам за пару секунд — убивает.
    pub fn close(&self) {
        let _ = self.writer.send(WriterCmd::Close);
        if let Some(kill) = self.kill.lock().unwrap().take() {
            let _ = kill.send(());
        }
    }
}

#[derive(serde::Deserialize, Default)]
struct Head {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    subtype: Option<String>,
    #[serde(default)]
    event: Option<EventHead>,
    #[serde(default)]
    is_error: Option<bool>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    message: Option<MessageHead>,
    #[serde(default)]
    request: Option<RequestHead>,
}

#[derive(serde::Deserialize, Default)]
struct EventHead {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    delta: Option<EventHead2>,
    #[serde(default)]
    content_block: Option<EventHead2>,
}

#[derive(serde::Deserialize, Default)]
struct EventHead2 {
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(serde::Deserialize, Default)]
struct MessageHead {
    #[serde(default)]
    model: Option<String>,
}

#[derive(serde::Deserialize, Default)]
struct RequestHead {
    #[serde(default)]
    subtype: Option<String>,
}

/// Строка stdout в журнал: вид и размер; ошибки, повторы и итог с ошибкой — целиком (до 8 КБ).
fn log_stdout(log: &SessionLog, line: &str, head: &Head) {
    let mut kind = head.kind.clone();
    if let Some(s) = head.subtype.as_deref().or(head.request.as_ref().and_then(|r| r.subtype.as_deref())) {
        kind = format!("{kind}/{s}");
    }
    if let Some(ev) = &head.event {
        kind = format!("{kind}/{}", ev.kind);
        if let Some(d) = ev.delta.as_ref().or(ev.content_block.as_ref()) {
            kind = format!("{kind}:{}", d.kind);
        }
        if ev.kind == "content_block_delta" {
            log.repeat(&kind, line.len());
            return;
        }
    }
    let synthetic = head.message.as_ref().and_then(|m| m.model.as_deref()) == Some("<synthetic>");
    let full = match head.kind.as_str() {
        "system" => !matches!(head.subtype.as_deref(), Some("init" | "status" | "session_state_changed")),
        "result" => head.is_error == Some(true) || head.subtype.as_deref() != Some("success"),
        "assistant" => head.error.is_some() || synthetic,
        "" => true,
        _ => false,
    };
    if full {
        log.write("stdout", &format!("{kind} ({} Б): {}", line.len(), clip(line, MAX_FIELD)));
    } else {
        log.write("stdout", &format!("{kind} ({} Б)", line.len()));
    }
}

/// Строка stdin в журнал: вид, размер (`len` — длина строки вместе с `\n`), сколько картинок (без текста).
fn summarize_stdin(v: &Value, len: usize) -> String {
    let mut out = v.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
    if let Some(s) = v.pointer("/request/subtype").and_then(Value::as_str) {
        out = format!("{out}/{s}");
    }
    out.push_str(&format!(" ({len} Б)"));
    if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
        let images: Vec<usize> = blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
            .map(|b| b.pointer("/source/data").and_then(Value::as_str).map_or(0, str::len))
            .collect();
        if !images.is_empty() {
            let sizes: Vec<String> = images.iter().map(|n| format!("{n} Б base64")).collect();
            out.push_str(&format!(", картинок {}: {}", images.len(), sizes.join(", ")));
        }
    }
    out
}

/// Ответ на управляющий запрос, который ещё не пришёл.
pub struct PendingResponse {
    id: String,
    subtype: String,
    rx: oneshot::Receiver<Result<Value, String>>,
    pending: PendingMap,
}

impl PendingResponse {
    pub async fn wait(self) -> anyhow::Result<Value> {
        let subtype = self.subtype;
        match tokio::time::timeout(CONTROL_TIMEOUT, self.rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(anyhow!("Claude Code control request failed ({subtype}): {e}")),
            Ok(Err(_)) => Err(anyhow!("Claude Code завершился")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&self.id);
                Err(anyhow!("Claude Code не ответил на {subtype}"))
            }
        }
    }
}

impl Drop for CliProcess {
    fn drop(&mut self) {
        self.close();
    }
}
