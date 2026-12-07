//! «Проверить серверы» в окне «MCP»: каждый сервер из `<id>-prod.json` запускается так же, как его запустит CLI
//! (окружение `shell_env::child_env` + `env` определения), и получает MCP `initialize` и `tools/list`.
//! Упал — видно код выхода и хвост stderr. Значения из `env`, `headers` и аргументов в выводе заменяются на `***`.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Итог проверки сервера (без секретов).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub name: String,
    pub transport: String,
    pub ok: bool,
    pub ms: u64,
    /// `serverInfo` из ответа: «mcp-grafana 1.6.3».
    pub server: Option<String>,
    pub tools: Option<usize>,
    pub error: Option<String>,
    /// Хвост stderr упавшего сервера (секреты вырезаны).
    pub stderr: Option<String>,
    /// Имена инструментов из `tools/list` (MCP проекта: `probe_mcp` куратора).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_names: Vec<String>,
    /// Токенов описаний инструментов в каждом запросе (оценка по `tools/list`, `board/mcp_pick.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_tokens: Option<u32>,
}

/// Имена инструментов из ответа `tools/list` и цена их описаний в токенах.
fn tool_names_of(v: &Value) -> Option<(Vec<String>, u32)> {
    let list = v.get("result")?.get("tools")?.as_array()?;
    Some((list.iter().map(|t| t.get("name").and_then(Value::as_str).unwrap_or("").to_string()).collect(), crate::board::mcp_pick::estimate_tools(list)))
}

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"slvs-probe","version":"1"}}}"#;

/// Значения, которые нельзя показывать: env, заголовки и длинные аргументы определения.
fn secrets_of(def: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in ["env", "headers"] {
        if let Some(m) = def.get(key).and_then(Value::as_object) {
            out.extend(m.iter().filter(|(k, _)| *k != "PATH").filter_map(|(_, v)| v.as_str()).map(String::from));
        }
    }
    if let Some(a) = def.get("args").and_then(Value::as_array) {
        out.extend(a.iter().filter_map(Value::as_str).map(|s| s.split_once('=').map(|(_, v)| v).unwrap_or(s).to_string()));
    }
    out.retain(|s| s.len() >= 6);
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

/// Вырезать секреты и пароли в URL (`://user:pass@`).
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut t = text.to_string();
    for s in secrets {
        t = t.replace(s.as_str(), "***");
    }
    let re = regex::Regex::new(r"://[^/\s:@]+:[^@\s/]+@").expect("regex");
    re.replace_all(&t, "://***@").into_owned()
}

fn tail(text: &str, lines: usize, chars: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    let s = all[start..].join("\n");
    let n = s.chars().count();
    if n > chars {
        s.chars().skip(n - chars).collect()
    } else {
        s
    }
}

fn server_info(v: &Value) -> Option<String> {
    let si = v.get("result")?.get("serverInfo")?;
    let name = si.get("name").and_then(Value::as_str).unwrap_or("?");
    Some(match si.get("version").and_then(Value::as_str) {
        Some(ver) => format!("{name} {ver}"),
        None => name.to_string(),
    })
}

async fn probe_stdio(name: &str, def: &Value, timeout: Duration) -> ProbeResult {
    let started = Instant::now();
    let secrets = secrets_of(def);
    let mut r = ProbeResult { name: name.into(), transport: "stdio".into(), ok: false, ms: 0, server: None, tools: None, error: None, stderr: None, tool_names: vec![], tool_tokens: None };
    let cmd = def.get("command").and_then(Value::as_str).unwrap_or_default();
    let args: Vec<String> = def.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    let mut env = desk_claude::shell_env::process_child_env(std::env::vars());
    if let Some(m) = def.get("env").and_then(Value::as_object) {
        for (k, v) in m {
            if let Some(v) = v.as_str() {
                env.retain(|(ek, _)| ek != k);
                env.push((k.clone(), v.to_string()));
            }
        }
    }
    let mut command = desk_claude::command::tokio_command(cmd);
    command
        .args(&args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            r.error = Some(redact(&format!("Не запустить {cmd}: {e}"), &secrets));
            r.ms = started.elapsed().as_millis() as u64;
            return r;
        }
    };
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = (&mut stderr).take(256 * 1024).read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    });
    let talk = async {
        stdin.write_all(format!("{INIT}\n").as_bytes()).await?;
        stdin.flush().await?;
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await? {
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
            match v.get("id").and_then(Value::as_i64) {
                Some(1) => {
                    if let Some(e) = v.get("error") {
                        return Ok::<_, std::io::Error>((None, None, Some(format!("initialize: {}", e.get("message").and_then(Value::as_str).unwrap_or("ошибка")))));
                    }
                    let info = server_info(&v);
                    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n").await?;
                    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n").await?;
                    stdin.flush().await?;
                    // Ждём список инструментов недолго: сервер уже ответил.
                    let rest = tokio::time::timeout(Duration::from_secs(5), async {
                        while let Ok(Some(l)) = lines.next_line().await {
                            if let Ok(t) = serde_json::from_str::<Value>(l.trim()) {
                                if t.get("id").and_then(Value::as_i64) == Some(2) {
                                    return tool_names_of(&t);
                                }
                            }
                        }
                        None
                    })
                    .await
                    .ok()
                    .flatten();
                    return Ok((Some(info.unwrap_or_else(|| "?".into())), rest, None));
                }
                _ => continue,
            }
        }
        Ok((None, None, Some("сервер закрыл stdout, не ответив на initialize".to_string())))
    };
    match tokio::time::timeout(timeout, talk).await {
        Ok(Ok((Some(info), tools, None))) => {
            r.ok = true;
            r.server = Some(info);
            r.tools = tools.as_ref().map(|(n, _)| n.len());
            r.tool_tokens = tools.as_ref().map(|(_, t)| *t);
            r.tool_names = tools.map(|(n, _)| n).unwrap_or_default().into_iter().filter(|n| !n.is_empty()).collect();
        }
        Ok(Ok((_, _, err))) => r.error = err.or(Some("нет ответа".into())),
        Ok(Err(e)) => r.error = Some(format!("обмен с сервером: {e}")),
        Err(_) => r.error = Some(format!("нет ответа на initialize за {} с", timeout.as_secs())),
    }
    let _ = child.start_kill();
    let status = tokio::time::timeout(Duration::from_secs(3), child.wait()).await.ok().and_then(|s| s.ok());
    let err_text = tokio::time::timeout(Duration::from_secs(2), err_task).await.ok().and_then(|r| r.ok()).unwrap_or_default();
    if !r.ok {
        if let Some(code) = status.and_then(|s| s.code()) {
            r.error = Some(format!("{} (код выхода {code})", r.error.clone().unwrap_or_default()));
        }
        let t = tail(&err_text, 15, 1500);
        if !t.is_empty() {
            r.stderr = Some(redact(&t, &secrets));
        }
    }
    r.error = r.error.map(|e| redact(&e, &secrets));
    r.ms = started.elapsed().as_millis() as u64;
    r
}

async fn probe_http(name: &str, def: &Value, timeout: Duration, http: &reqwest::Client) -> ProbeResult {
    let started = Instant::now();
    let secrets = secrets_of(def);
    let transport = def.get("type").and_then(Value::as_str).unwrap_or("http").to_string();
    let mut r = ProbeResult { name: name.into(), transport: transport.clone(), ok: false, ms: 0, server: None, tools: None, error: None, stderr: None, tool_names: vec![], tool_tokens: None };
    let url = def.get("url").and_then(Value::as_str).unwrap_or_default();
    let mut req = if transport == "sse" {
        http.get(url).header("Accept", "text/event-stream")
    } else {
        http.post(url).header("Accept", "application/json, text/event-stream").header("Content-Type", "application/json").body(INIT)
    };
    let headers: Vec<(String, String)> = def
        .get("headers")
        .and_then(Value::as_object)
        .map(|h| h.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect())
        .unwrap_or_default();
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }
    match req.timeout(timeout).send().await {
        Ok(res) => {
            let code = res.status().as_u16();
            if res.status().is_success() {
                r.ok = true;
                if transport != "sse" {
                    let session = res.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
                    let body = tokio::time::timeout(Duration::from_secs(5), res.text()).await.ok().and_then(|b| b.ok()).unwrap_or_default();
                    r.server = rpc_body(&body).and_then(|v| server_info(&v));
                    // Список инструментов: initialized + tools/list в той же сессии (Mcp-Session-Id).
                    let post = |body: &'static str| {
                        let mut q = http.post(url).header("Accept", "application/json, text/event-stream").header("Content-Type", "application/json").body(body);
                        for (k, v) in &headers {
                            q = q.header(k.as_str(), v.as_str());
                        }
                        if let Some(s) = &session {
                            q = q.header("Mcp-Session-Id", s.as_str());
                        }
                        q.timeout(Duration::from_secs(5))
                    };
                    let _ = post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).send().await;
                    if let Ok(res) = post(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#).send().await {
                        let body = tokio::time::timeout(Duration::from_secs(5), res.text()).await.ok().and_then(|b| b.ok()).unwrap_or_default();
                        if let Some((names, tokens)) = rpc_body(&body).as_ref().and_then(tool_names_of) {
                            r.tools = Some(names.len());
                            r.tool_tokens = Some(tokens);
                            r.tool_names = names.into_iter().filter(|n| !n.is_empty()).collect();
                        }
                    }
                }
            } else if code == 401 || code == 403 {
                r.error = Some(format!("отказ в доступе ({code}): проверьте токен в headers"));
            } else {
                r.error = Some(format!("ответ {code}"));
            }
        }
        Err(e) => r.error = Some(redact(&format!("{}", crate::redmine::fetch_failed(e)), &secrets)),
    }
    r.ms = started.elapsed().as_millis() as u64;
    r
}

/// Тело ответа Streamable HTTP: обычный JSON или `data:` события SSE.
fn rpc_body(body: &str) -> Option<Value> {
    let json_part = body.lines().find_map(|l| l.strip_prefix("data:")).map(str::trim).unwrap_or(body.trim());
    serde_json::from_str::<Value>(json_part).ok()
}

/// Проверить один сервер (определение уже с подставленными значениями).
pub async fn probe_one(name: &str, def: &Value, timeout: Duration) -> ProbeResult {
    if def.get("command").is_some() {
        probe_stdio(name, def, timeout).await
    } else {
        probe_http(name, def, timeout, &reqwest::Client::new()).await
    }
}

/// Проверить все серверы файла (параллельно).
pub async fn probe_file(config_file: &Path, timeout: Duration) -> Vec<ProbeResult> {
    let Some(v) = std::fs::read_to_string(config_file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return vec![] };
    let http = reqwest::Client::new();
    let servers = super::servers_in(&v);
    let futs = servers.iter().map(|(name, def)| {
        let http = http.clone();
        async move {
            if def.get("command").is_some() {
                probe_stdio(name, def, timeout).await
            } else {
                probe_http(name, def, timeout, &http).await
            }
        }
    });
    futures::future::join_all(futs).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_values_and_url_passwords() {
        let def = json!({"command": "x", "args": ["--dsn=postgres://u:hunter22@db/prod"], "env": {"TOKEN": "glpat-abcdef", "PATH": "/usr/bin:/bin", "S": "abc"}});
        let s = secrets_of(&def);
        let text = "auth glpat-abcdef failed; dsn postgres://u:hunter22@db/prod; other mysql://a:b@h; PATH /usr/bin:/bin abc";
        let out = redact(text, &s);
        assert!(!out.contains("glpat-abcdef") && !out.contains("hunter22") && !out.contains("a:b@"), "{out}");
        assert!(out.contains("/usr/bin:/bin"), "PATH не секрет");
        assert!(out.contains(" abc"), "короткие значения не трогаем");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probes_stdio_ok_and_failing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("good.sh");
        std::fs::write(
            &good,
            "#!/bin/sh\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"fake\",\"version\":\"1.0\"}}}'\nread l\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{},{}]}}'\nsleep 5\n",
        )
        .unwrap();
        let bad = tmp.path().join("bad.sh");
        std::fs::write(&bad, "#!/bin/sh\necho \"boom: token $SECRET_TOKEN rejected\" >&2\nexit 3\n").unwrap();
        for f in [&good, &bad] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let file = tmp.path().join("acme-prod.json");
        let cfg = json!({"mcpServers": {
            "good": {"command": good.to_string_lossy()},
            "bad": {"command": bad.to_string_lossy(), "env": {"SECRET_TOKEN": "s3cr3t-value"}},
            "missing": {"command": tmp.path().join("nope").to_string_lossy()},
        }});
        std::fs::write(&file, cfg.to_string()).unwrap();
        let res = probe_file(&file, Duration::from_secs(5)).await;
        let by = |n: &str| res.iter().find(|r| r.name == n).unwrap().clone();
        let g = by("good");
        assert!(g.ok, "{g:?}");
        assert_eq!(g.server.as_deref(), Some("fake 1.0"));
        assert_eq!(g.tools, Some(2));
        let b = by("bad");
        assert!(!b.ok);
        assert!(b.error.as_deref().unwrap().contains("код выхода 3"), "{b:?}");
        let stderr = b.stderr.unwrap();
        assert!(stderr.contains("boom") && !stderr.contains("s3cr3t-value"), "{stderr}");
        assert!(by("missing").error.unwrap().contains("Не запустить"));
    }
}
