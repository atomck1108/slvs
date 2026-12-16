//! Поддельный `claude` для тестов desk-claude: говорит протоколом stream-json, как настоящий CLI,
//! но без модели. Сценарий выбирается текстом сообщения:
//!
//! - `bash <команда>` — вызов Bash: can_use_tool, результат зависит от ответа;
//! - `agtx <project_id>` — вызов `mcp__agtx__list_tasks` (сначала хуки PreToolUse, потом can_use_tool);
//! - `ask` — AskUserQuestion; `cancel` — can_use_tool, тут же отозванный control_cancel_request;
//! - `hang` — начинает печатать и ждёт interrupt; `crash` — падает с кодом 3;
//! - `stall` — как зависший провайдер: stderr с ошибкой, `api_retry` 3/10 и тишина до interrupt;
//! - `ede` — итог error_during_execution с `[ede_diagnostic] … stop_reason=tool_use`;
//! - `noimages` — ход кончается ошибкой «image input is not supported»; `slow <мс>` — ответ через паузу;
//! - `nomodel` — ход кончается ошибкой 400 «model … is not supported», `ratelimit` — 429 с
//!   `retry-after: 3600` (на `cursor/…` — оба обычным ответом);
//! - `stream <n>` — длинный ответ из n дельт по 10 мс;
//! - `work <n>` — долгий ход: n шагов «текст стримом + разный Bash с результатом», шаг ~0,4 с (замеры ленты);
//! - `loop <n>` — как модель, что не видит результатов: n раз тот же текст и тот же Bash с пустым
//!   результатом (без can_use_tool), пока не придёт interrupt; дожила до конца — `mcp__slvs__send_to_task`
//!   через хуки PreToolUse (ответ хука — в результате);
//! - `/clear` — сброс разговора: новый id в том же процессе, итог без ответа;
//! - `/compact …` — команда сжатия: `compact_boundary` и итог без ответа;
//! - `compact` — как автосжатие CLI (`status: compacting`, `compact_boundary`), потом обычный ответ;
//! - `ctx <n>` — обычный ответ, у которого контекст (usage) — n токенов;
//! - `model?` — ответ «model: <модель>» (`--model` или последний `set_model`; алиас `opus`/`sonnet`/…
//!   разрешается слотом `ANTHROPIC_DEFAULT_<АЛИАС>_MODEL`, как у настоящего CLI);
//! - `envelope` — на `cursor/…` ход кончается ошибкой плагина Cursor «executor envelope exceeds 4 MiB»
//!   (ответ с `error: unknown`, итог `is_error` без текста), на других — обычный ответ;
//! - `toolcall <имя>\t<input JSON>\t<результат или @файл>` — готовый вызов инструмента с результатом (без
//!   can_use_tool) и короткий ответ: лента панели с `Read` картинки, `mcp__slvs__show_image` и т. п.;
//! - `subagents [мс]` — три субагента (Agent): два параллельных (во втором — вложенный), третий в
//!   фоне (`task_notification`); Bash первого просит разрешение с `agent_id`; шаги — через паузу (400 мс);
//! - `rm <путь>` — `rm -rf <путь>`, как удаление рабочей папки: в авто-режиме — молчаливый отказ
//!   проверки безопасности (`permission_denied`, `decision_reason_type: "safetyCheck"`, без can_use_tool),
//!   в остальных — can_use_tool с её причиной и после «разрешить» настоящее удаление; служебная записка
//!   панели о проверке безопасности — повтор последнего такого вызова;
//! - `selfturn <мс>` — ответ и итог, потом CLI сам (без сообщения) начинает новый ход, как после
//!   фоновой команды: через паузу ответ и итог;
//! - `say <текст>` — ответ ровно этим текстом (`\n` — перевод строки): разметка ответа на стенде;
//! - любой другой текст — ответ «echo: <текст>» стримом.
//!
//! `FAKE_CLAUDE_REPLAY=<файл>` — вместо сценария проиграть записанный вывод настоящего CLI
//! (control_request из записи отправляются хосту, и проигрывание ждёт ответа).
//!
//! `FAKE_CLAUDE_TAIL=<текст>` — ответ «echo» кончается абзацем с этим текстом (`\n` — перевод строки):
//! стенд, где на обычную фразу хозяина нужен ответ с разметкой.
//!
//! `FAKE_CLAUDE_LOG=<файл>` — сюда пишутся argv, нужные переменные окружения и все строки stdin.
//!
//! `FAKE_CLAUDE_TRANSCRIPT=1` — сценарии `subagents`, `work N` и ответ «echo» пишут транскрипт как CLI
//! (`<конфиг>/projects/<папка>/<id>.jsonl`, у субагентов — `<id>/subagents/agent-*.jsonl` с `.meta.json`):
//! история после перезапуска панели и выжимка прежнего разговора в передаче дел.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

struct Shared {
    out: Mutex<std::io::Stdout>,
    log: Option<Mutex<std::fs::File>>,
    responses: Mutex<HashMap<String, Value>>,
    cv: Condvar,
    hooks: Mutex<Vec<(String, Vec<String>)>>,
    mode: Mutex<String>,
    /// `--model` или последний `set_model`; уходит в `init` и в ответ на «model?».
    model: Mutex<Option<String>>,
    interrupted: AtomicBool,
    session_id: Mutex<String>,
    seq: AtomicU64,
    /// Путь последнего `rm <путь>`: его повторяет ответ на записку панели о проверке безопасности.
    last_rm: Mutex<Option<String>>,
}

impl Shared {
    fn send(&self, v: Value) {
        let mut out = self.out.lock().unwrap();
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.log {
            let mut f = log.lock().unwrap();
            let _ = writeln!(f, "{line}");
        }
    }

    fn next_id(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.seq.fetch_add(1, Ordering::SeqCst))
    }

    fn uuid(&self) -> String {
        format!("00000000-0000-4000-8000-{:012x}", self.seq.fetch_add(1, Ordering::SeqCst))
    }

    /// Запрос к хосту и ожидание его control_response.
    fn ask(&self, request: Value) -> Value {
        let id = self.next_id("req");
        self.send(json!({ "type": "control_request", "request_id": id, "request": request }));
        self.wait(&id)
    }

    fn wait(&self, id: &str) -> Value {
        let mut map = self.responses.lock().unwrap();
        loop {
            if let Some(v) = map.remove(id) {
                return v;
            }
            map = self.cv.wait(map).unwrap();
        }
    }

    fn base(&self, mut v: Value) -> Value {
        v["session_id"] = json!(self.session_id.lock().unwrap().clone());
        v["uuid"] = json!(self.uuid());
        v
    }
}

/// Модель, на которую уйдёт запрос: алиас — через слот окружения (как CLI).
fn served_model(shared: &Shared) -> String {
    let m = shared.model.lock().unwrap().clone().unwrap_or_else(|| "fake-model".into());
    let slot = match m.as_str() {
        "opus" => "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "sonnet" => "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "haiku" => "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "fable" => "ANTHROPIC_DEFAULT_FABLE_MODEL",
        _ => return m,
    };
    std::env::var(slot).ok().filter(|v| !v.is_empty()).unwrap_or(m)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| args.iter().find_map(|a| a.strip_prefix(&format!("{name}=")).map(str::to_string));
    let log = std::env::var("FAKE_CLAUDE_LOG").ok().map(|p| {
        Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(p).expect("log"))
    });
    let session_id = arg("--resume").unwrap_or_else(|| format!("00000000-0000-4000-9000-{:012x}", std::process::id()));
    let shared = Arc::new(Shared {
        out: Mutex::new(std::io::stdout()),
        log,
        responses: Mutex::new(HashMap::new()),
        cv: Condvar::new(),
        hooks: Mutex::new(Vec::new()),
        mode: Mutex::new(arg("--permission-mode").unwrap_or_else(|| "default".into())),
        model: Mutex::new(arg("--model")),
        interrupted: AtomicBool::new(false),
        session_id: Mutex::new(session_id),
        // id вызовов и записей уникальны и между процессами: `--resume` того же разговора не повторяет прежние.
        seq: AtomicU64::new(((std::process::id() as u64) << 20) + 1),
        last_rm: Mutex::new(None),
    });
    let env: HashMap<&str, Option<String>> = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_ENTRYPOINT",
        "BASH_MAX_OUTPUT_LENGTH",
        "MAX_MCP_OUTPUT_TOKENS",
        "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
        "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    ]
        .into_iter()
        .chain(desk_claude::model_env::SLOT_VARS)
        .map(|k| (k, std::env::var(k).ok()))
        .collect();
    shared.log(&json!({ "argv": args, "cwd": std::env::current_dir().unwrap(), "env": env }).to_string());

    // Читатель stdin: управляющие запросы обслуживает сам, сообщения пользователя — в канал.
    let (tx, rx) = mpsc::channel::<String>();
    let reader = shared.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            reader.log(&line);
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["type"].as_str() {
                Some("control_response") => {
                    let id = v["response"]["request_id"].as_str().unwrap_or("").to_string();
                    reader.responses.lock().unwrap().insert(id, v["response"].clone());
                    reader.cv.notify_all();
                }
                Some("control_request") => {
                    let id = v["request_id"].as_str().unwrap_or("").to_string();
                    let req = &v["request"];
                    let ok = |response: Value| {
                        reader.send(json!({ "type": "control_response", "response": { "subtype": "success", "request_id": id, "response": response } }))
                    };
                    match req["subtype"].as_str() {
                        Some("initialize") => {
                            let mut hooks = reader.hooks.lock().unwrap();
                            for m in req["hooks"]["PreToolUse"].as_array().into_iter().flatten() {
                                let ids = m["hookCallbackIds"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                                hooks.push((m["matcher"].as_str().unwrap_or("").to_string(), ids));
                            }
                            ok(json!({ "commands": [], "models": [] }));
                        }
                        Some("interrupt") => {
                            reader.interrupted.store(true, Ordering::SeqCst);
                            ok(json!({}));
                        }
                        Some("set_permission_mode") => {
                            let mode = req["mode"].as_str().unwrap_or("default").to_string();
                            *reader.mode.lock().unwrap() = mode.clone();
                            ok(json!({}));
                            reader.send(reader.base(json!({ "type": "system", "subtype": "status", "status": null, "permissionMode": mode })));
                        }
                        Some("set_model") => {
                            *reader.model.lock().unwrap() = req["model"].as_str().map(String::from);
                            ok(json!({}));
                        }
                        other => reader.send(json!({ "type": "control_response", "response": { "subtype": "error", "request_id": id, "error": format!("Unsupported control request subtype: {other:?}") } })),
                    }
                }
                Some("user") => {
                    let _ = tx.send(line);
                }
                _ => {}
            }
        }
    });

    let mut initialized = false;
    let mut total_cost = 0.0;
    for line in rx {
        let v: Value = serde_json::from_str(&line).unwrap();
        let content = &v["message"]["content"];
        let text = match content {
            Value::String(s) => s.clone(),
            Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        if let Ok(path) = std::env::var("FAKE_CLAUDE_REPLAY") {
            replay(&shared, &path);
            continue;
        }
        if !initialized {
            initialized = true;
            let mode = shared.mode.lock().unwrap().clone();
            // Серверы из `--mcp-config=<файл>` — подключены, как у настоящего CLI.
            let mut servers = vec![json!({ "name": "agtx", "status": "connected" })];
            for a in std::env::args().filter_map(|a| a.strip_prefix("--mcp-config=").map(str::to_string)) {
                let cfg: Value = std::fs::read_to_string(&a).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                if let Some(m) = cfg["mcpServers"].as_object() {
                    servers.extend(m.keys().map(|k| json!({ "name": k, "status": "connected" })));
                }
            }
            shared.send(shared.base(json!({
                "type": "system", "subtype": "init", "cwd": std::env::current_dir().unwrap(), "tools": ["Bash"],
                "mcp_servers": servers, "model": served_model(&shared), "permissionMode": mode,
                "slash_commands": [], "apiKeySource": "none", "claude_code_version": "0.0.0-fake", "output_style": "default",
                "agents": [], "skills": [], "plugins": [], "future_field": { "x": 1 }
            })));
        }
        shared.interrupted.store(false, Ordering::SeqCst);
        let images = content.as_array().map(|b| b.iter().filter(|x| x["type"] == "image").count()).unwrap_or(0);
        total_cost += 0.01;
        // Последняя строка текста, не считая строк вложений (несколько сообщений одним — последнее).
        let first = text.lines().rev().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("[Вложение")).unwrap_or("").to_string();
        if text.trim() == "/clear" {
            // Как CLI: сброс разговора, новый id в том же процессе, итог без ответа модели.
            shared.send(shared.base(json!({ "type": "conversation_reset" })));
            *shared.session_id.lock().unwrap() = format!("00000000-0000-4000-9000-{:012x}", shared.seq.fetch_add(1, Ordering::SeqCst) + 0x1000);
            shared.send(shared.base(json!({
                "type": "system", "subtype": "init", "cwd": std::env::current_dir().unwrap(), "tools": ["Bash"],
                "mcp_servers": [], "model": served_model(&shared), "permissionMode": shared.mode.lock().unwrap().clone(),
                "slash_commands": [], "apiKeySource": "none", "claude_code_version": "0.0.0-fake", "output_style": "default",
                "agents": [], "skills": [], "plugins": []
            })));
            shared.send(shared.base(json!({
                "type": "result", "subtype": "success", "is_error": false, "duration_ms": 5, "num_turns": 0,
                "total_cost_usd": total_cost, "result": "", "permission_denials": []
            })));
            continue;
        }
        if text.trim_start().starts_with("/compact") {
            // Команда сжатия (как у CLI): граница сжатия и итог без ответа модели.
            shared.send(shared.base(json!({ "type": "system", "subtype": "status", "status": "compacting" })));
            shared.send(shared.base(json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "manual", "pre_tokens": 150000 } })));
            shared.send(shared.base(json!({
                "type": "result", "subtype": "success", "is_error": false, "duration_ms": 5, "num_turns": 1,
                "total_cost_usd": total_cost, "result": "", "permission_denials": []
            })));
            continue;
        }
        if first == "compact" {
            // Как CLI при автосжатии: «сжимаю», граница сжатия, дальше обычный ответ.
            shared.send(shared.base(json!({ "type": "system", "subtype": "status", "status": "compacting" })));
            shared.send(shared.base(json!({ "type": "system", "subtype": "compact_boundary", "compact_metadata": { "trigger": "auto", "pre_tokens": 190000 } })));
            shared.send(shared.base(json!({ "type": "system", "subtype": "status", "status": null })));
        }
        if first == "crash" {
            eprintln!("boom\nfatal: fake crash");
            std::process::exit(3);
        } else if first == "hang" {
            let msg = shared.next_id("msg");
            stream_text_start(&shared, &msg, "working");
            while !shared.interrupted.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            shared.send(shared.base(json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 5, "num_turns": 1,
                "total_cost_usd": total_cost, "errors": ["Interrupted by user"], "permission_denials": []
            })));
            continue;
        } else if first == "ede" {
            // Ход оборвался после вызова инструмента: CLI отдаёт итог error_during_execution с
            // диагностикой `[ede_diagnostic]` (как у владельца через CLIProxy).
            shared.send(shared.base(json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 1_293_000, "num_turns": 7,
                "total_cost_usd": total_cost, "errors": ["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use"], "permission_denials": []
            })));
            continue;
        } else if first == "envelope" && served_model(&shared).starts_with("cursor/") {
            // Плагин Cursor в CLIProxy: запрос (весь транскрипт) больше 4 МиБ.
            let err = "API Error: 400 executor envelope exceeds 4 MiB";
            shared.send(shared.base(json!({
                "type": "assistant", "parent_tool_use_id": null, "error": "unknown",
                "message": { "id": shared.next_id("msg"), "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": err }] }
            })));
            shared.send(shared.base(json!({
                "type": "result", "subtype": "success", "is_error": true, "duration_ms": 6000, "num_turns": 1,
                "total_cost_usd": total_cost, "result": "", "permission_denials": []
            })));
            continue;
        } else if (first == "nomodel" || first == "ratelimit") && !shared.model.lock().unwrap().as_deref().is_some_and(|m| m.starts_with("cursor/")) {
            let err = if first == "nomodel" {
                "API Error: 400 {\"error\":{\"message\":\"model fake-x is not supported\"}}"
            } else {
                "API Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}} retry-after: 3600"
            };
            shared.send(shared.base(json!({
                "type": "assistant", "parent_tool_use_id": null,
                "message": { "id": shared.next_id("msg"), "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": err }] }
            })));
            shared.send(shared.base(json!({
                "type": "result", "subtype": "success", "is_error": true, "duration_ms": 5, "num_turns": 1,
                "total_cost_usd": total_cost, "result": err, "permission_denials": []
            })));
            continue;
        } else if first == "stall" || first == "noimages" {
            // Как зависший провайдер CLIProxy: запрос ушёл, ответа нет; CLI повторяет и ждёт.
            // `noimages` — провайдер отказал в картинках и ход кончился ошибкой.
            shared.send(shared.base(json!({ "type": "system", "subtype": "status", "status": "requesting" })));
            if first == "noimages" {
                let err = "API Error: 400 {\"error\":{\"message\":\"cursor: image input is not supported for this model\"}}";
                shared.send(shared.base(json!({
                    "type": "assistant", "parent_tool_use_id": null,
                    "message": { "id": shared.next_id("msg"), "role": "assistant", "model": "<synthetic>", "content": [{ "type": "text", "text": err }] }
                })));
                shared.send(shared.base(json!({
                    "type": "result", "subtype": "success", "is_error": true, "duration_ms": 5, "num_turns": 1,
                    "total_cost_usd": total_cost, "result": err, "permission_denials": []
                })));
                continue;
            }
            eprintln!("[proxy] upstream error: 502 Bad Gateway from cursor");
            shared.send(shared.base(json!({
                "type": "system", "subtype": "api_retry", "attempt": 3, "max_retries": 10, "retry_delay_ms": 4000,
                "error_status": 502, "error": "server_error"
            })));
            while !shared.interrupted.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            shared.send(shared.base(json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 5, "num_turns": 1,
                "total_cost_usd": total_cost, "errors": ["Interrupted by user"], "permission_denials": []
            })));
            continue;
        } else if let Some(n) = first.strip_prefix("slow ").and_then(|n| n.trim().parse::<u64>().ok()) {
            std::thread::sleep(Duration::from_millis(n));
            let msg = shared.next_id("msg");
            let reply = format!("slow done: {text_lines} lines, images: {images}", text_lines = text.lines().count());
            stream_text_start(&shared, &msg, &reply);
            let message = json!({ "id": msg, "role": "assistant", "content": [{ "type": "text", "text": reply }] });
            record(&shared, None, "user", json!({ "role": "user", "content": text }));
            record(&shared, None, "assistant", message.clone());
            shared.send(shared.base(json!({ "type": "assistant", "parent_tool_use_id": null, "message": message })));
        } else if let Some(n) = first.strip_prefix("selfturn ").and_then(|n| n.trim().parse::<u64>().ok()) {
            // Как фоновая команда CLI: ход кончился, через паузу CLI сам начинает новый ход (без
            // сообщения хоста) — модель отвечает на итог фоновой задачи.
            say(&shared, None, None, &served_model(&shared), json!([{ "type": "text", "text": "запустила в фоне" }]));
            shared.send(shared.base(json!({
                "type": "result", "subtype": "success", "is_error": false, "duration_ms": 5, "num_turns": 1,
                "total_cost_usd": total_cost, "result": "ok", "permission_denials": []
            })));
            std::thread::sleep(Duration::from_millis(n));
            say(&shared, None, None, &served_model(&shared), json!([{ "type": "text", "text": "фон готов" }]));
        } else if let Some(path) = first.strip_prefix("rm ") {
            run_rm(&shared, path.trim());
        } else if text.contains("Отказ выше дала встроенная проверка безопасности") && shared.last_rm.lock().unwrap().is_some() {
            let path = shared.last_rm.lock().unwrap().clone().unwrap_or_default();
            run_rm(&shared, &path);
        } else if let Some(cmd) = first.strip_prefix("bash ") {
            run_tool(&shared, "Bash", json!({ "command": cmd, "description": "fake" }), false);
        } else if let Some(pid) = first.strip_prefix("agtx ") {
            run_tool(&shared, "mcp__agtx__list_tasks", json!({ "project_id": pid }), false);
        } else if let Some(n) = first.strip_prefix("loop ").and_then(|n| n.trim().parse::<usize>().ok()) {
            if run_loop(&shared, n) {
                shared.send(shared.base(json!({
                    "type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 5, "num_turns": n,
                    "total_cost_usd": total_cost, "errors": ["Interrupted by user"], "permission_denials": []
                })));
                continue;
            }
        } else if first == "ask" {
            run_tool(
                &shared,
                "AskUserQuestion",
                json!({ "questions": [{ "question": "Какой цвет?", "header": "Цвет", "multiSelect": false,
                    "options": [{ "label": "Синий", "description": "холодный" }, { "label": "Красный", "description": "тёплый" }] }] }),
                false,
            );
        } else if first == "cancel" {
            run_tool(&shared, "Bash", json!({ "command": "sleep 100" }), true);
        } else if let Some(n) = first.strip_prefix("stream ").and_then(|n| n.trim().parse::<usize>().ok()) {
            stream_long(&shared, n);
        } else if let Some(rest) = first.strip_prefix("toolcall ") {
            let mut parts = rest.splitn(3, '\t');
            let name = parts.next().unwrap_or("Bash").to_string();
            let input: Value = parts.next().and_then(|i| serde_json::from_str(i).ok()).unwrap_or(json!({}));
            // «@<файл>» — результат из файла (длинный JSON не засоряет сообщение).
            let result = match parts.next().unwrap_or("") {
                r if r.starts_with('@') => std::fs::read_to_string(&r[1..]).unwrap_or_default(),
                r => r.to_string(),
            };
            let msg = shared.next_id("msg");
            let tool_id = shared.next_id("toolu");
            shared.send(shared.base(json!({
                "type": "assistant", "parent_tool_use_id": null,
                "message": { "id": msg, "role": "assistant", "model": served_model(&shared), "content": [{ "type": "tool_use", "id": tool_id, "name": name, "input": input }] }
            })));
            shared.send(shared.base(json!({
                "type": "user", "parent_tool_use_id": null,
                "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": result, "is_error": false }] }
            })));
            let msg = shared.next_id("msg");
            let reply = "Готово.";
            stream_text_start(&shared, &msg, reply);
            shared.send(shared.base(json!({
                "type": "assistant", "parent_tool_use_id": null,
                "message": { "id": msg, "role": "assistant", "model": served_model(&shared), "content": [{ "type": "text", "text": reply }] }
            })));
        } else if first == "subagents" || first.starts_with("subagents ") {
            let pause = first.strip_prefix("subagents ").and_then(|n| n.trim().parse::<u64>().ok()).unwrap_or(400);
            run_subagents(&shared, &text, pause);
        } else if let Some(n) = first.strip_prefix("work ").and_then(|n| n.trim().parse::<usize>().ok()) {
            record(&shared, None, "user", json!({ "role": "user", "content": text }));
            if run_work(&shared, n) {
                shared.send(shared.base(json!({
                    "type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 5, "num_turns": n,
                    "total_cost_usd": total_cost, "errors": ["Interrupted by user"], "permission_denials": []
                })));
                continue;
            }
        } else {
            let msg = shared.next_id("msg");
            // «ctx <n>» — ответ с контекстом в n токенов (длинный разговор).
            let ctx_tokens = first.strip_prefix("ctx ").and_then(|n| n.trim().parse::<u64>().ok()).unwrap_or(100);
            let reply = if first == "model?" {
                format!("model: {}", served_model(&shared))
            } else if let Some(say) = first.strip_prefix("say ") {
                say.replace("\\n", "\n")
            } else {
                let echo = format!("echo: {first} (images: {images})");
                // Стенд: ответ на обычную фразу хозяина с заданным хвостом.
                match std::env::var("FAKE_CLAUDE_TAIL") {
                    Ok(tail) if !tail.is_empty() => format!("{echo}\n\n{}", tail.replace("\\n", "\n")),
                    _ => echo,
                }
            };
            stream_text_start(&shared, &msg, &reply);
            // «resolve» — как модель «авто» CLIProxy: ответила другая, конкретная модель.
            let served = if first == "resolve" {
                "cursor/gpt-5".to_string()
            } else {
                served_model(&shared)
            };
            let message = json!({ "id": msg, "role": "assistant", "model": served, "content": [{ "type": "text", "text": reply }],
                "usage": { "input_tokens": ctx_tokens, "output_tokens": 7, "cache_read_input_tokens": 50, "cache_creation_input_tokens": 3 } });
            record(&shared, None, "user", json!({ "role": "user", "content": text }));
            record(&shared, None, "assistant", message.clone());
            shared.send(shared.base(json!({ "type": "assistant", "parent_tool_use_id": null, "message": message })));
        }
        shared.send(shared.base(json!({
            "type": "result", "subtype": "success", "is_error": false, "duration_ms": 12, "num_turns": 1,
            "total_cost_usd": total_cost, "result": "ok", "permission_denials": [], "brand_new_field": [1, 2],
            "usage": { "input_tokens": 100, "output_tokens": 9, "cache_read_input_tokens": 50, "cache_creation_input_tokens": 3 }
        })));
    }
}

/// Транскрипт как у CLI: строка в основной файл (`agent` = None) или в файл субагента.
fn record(shared: &Shared, agent: Option<&str>, kind: &str, message: Value) {
    static LAST: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    if std::env::var("FAKE_CLAUDE_TRANSCRIPT").ok().as_deref() != Some("1") {
        return;
    }
    let session = shared.session_id.lock().unwrap().clone();
    let cwd = std::env::current_dir().unwrap().to_string_lossy().to_string();
    let dir = desk_claude::history::claude_config_dir().join("projects").join(desk_claude::history::project_slug(&cwd));
    let path = match agent {
        Some(a) => dir.join(&session).join("subagents").join(format!("agent-{a}.jsonl")),
        None => dir.join(format!("{session}.jsonl")),
    };
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let key = path.to_string_lossy().to_string();
    let uuid = shared.uuid();
    let mut last = LAST.lock().unwrap();
    let last = last.get_or_insert_with(HashMap::new);
    // После `--resume` — как CLI: продолжение от последней записи файла, а не новый корень.
    if !last.contains_key(&key) {
        let tail = std::fs::read_to_string(&path).ok().and_then(|t| t.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()?["uuid"].as_str().map(str::to_string)));
        if let Some(t) = tail {
            last.insert(key.clone(), t);
        }
    }
    let parent = last.insert(key, uuid.clone());
    let line = json!({
        "parentUuid": parent, "isSidechain": agent.is_some(), "agentId": agent, "type": kind, "message": message, "uuid": uuid,
        "timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "sessionId": session, "cwd": cwd
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

/// `agent-<id>.meta.json` рядом с лентой субагента.
fn record_meta(shared: &Shared, agent: &str, tool_use_id: &str, input: &Value, finished: bool) {
    if std::env::var("FAKE_CLAUDE_TRANSCRIPT").ok().as_deref() != Some("1") {
        return;
    }
    let session = shared.session_id.lock().unwrap().clone();
    let cwd = std::env::current_dir().unwrap().to_string_lossy().to_string();
    let dir = desk_claude::history::claude_config_dir().join("projects").join(desk_claude::history::project_slug(&cwd)).join(session).join("subagents");
    let _ = std::fs::create_dir_all(&dir);
    let background = input["run_in_background"] == true;
    let meta = json!({
        "agentType": input["subagent_type"], "description": input["description"], "toolUseId": tool_use_id, "spawnDepth": 1,
        "requestShape": if background { "background" } else { "foreground" }, "finished": finished
    });
    let _ = std::fs::write(dir.join(format!("agent-{agent}.meta.json")), meta.to_string());
}

/// Ответ модели (`parent` — вызов субагента, `agent` — его id для транскрипта).
fn say(shared: &Shared, parent: Option<&str>, agent: Option<&str>, model: &str, content: Value) {
    let message = json!({ "id": shared.next_id("msg"), "role": "assistant", "model": model, "content": content });
    shared.send(shared.base(json!({ "type": "assistant", "parent_tool_use_id": parent, "message": message })));
    record(shared, agent, "assistant", message);
}

/// Результат вызова `tool_id` в ленту `parent`.
fn reply(shared: &Shared, parent: Option<&str>, agent: Option<&str>, tool_id: &str, text: &str, is_error: bool) {
    let message = json!({ "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": text, "is_error": is_error }] });
    shared.send(shared.base(json!({ "type": "user", "parent_tool_use_id": parent, "message": message })));
    record(shared, agent, "user", message);
}

/// Субагент получил задание: первая запись его транскрипта и `task_started`.
fn start_agent(shared: &Shared, agent: &str, tool_id: &str, input: &Value) {
    record(shared, Some(agent), "user", json!({ "role": "user", "content": input["prompt"] }));
    record_meta(shared, agent, tool_id, input, false);
    shared.send(shared.base(json!({
        "type": "system", "subtype": "task_started", "task_id": agent, "tool_use_id": tool_id, "description": input["description"],
        "subagent_type": input["subagent_type"], "is_backgrounded": input["run_in_background"] == true, "task_type": "local_agent"
    })));
}

/// `subagents [мс]`: два параллельных субагента (во втором — вложенный) и фоновый.
fn run_subagents(shared: &Shared, prompt: &str, pause: u64) {
    let wait = || std::thread::sleep(Duration::from_millis(pause));
    let main = served_model(shared);
    let (sonnet, haiku) = ("claude-sonnet-5-5", "claude-haiku-5-5");
    record(shared, None, "user", json!({ "role": "user", "content": prompt }));
    let (t1, t2, t3) = (shared.next_id("toolu"), shared.next_id("toolu"), shared.next_id("toolu"));
    let in1 = json!({ "description": "Проверить тесты веба", "subagent_type": "general-purpose", "prompt": "Запусти yarn typecheck и yarn test, доложи итог." });
    let in2 = json!({ "description": "Найти разбор parent_tool_use_id", "subagent_type": "Explore", "prompt": "Найди, где разбирается parent_tool_use_id." });
    let in3 = json!({ "description": "Собрать заметки в фоне", "subagent_type": "general-purpose", "prompt": "Собери заметки по задаче.", "run_in_background": true });
    say(shared, None, None, &main, json!([
        { "type": "text", "text": "Запускаю субагентов." },
        { "type": "tool_use", "id": t1, "name": "Agent", "input": in1 },
        { "type": "tool_use", "id": t2, "name": "Agent", "input": in2 },
        { "type": "tool_use", "id": t3, "name": "Agent", "input": in3 }
    ]));
    let (f1, f2, f3, f4) = (shared.next_id("fa"), shared.next_id("fa"), shared.next_id("fa"), shared.next_id("fa"));
    start_agent(shared, &f1, &t1, &in1);
    start_agent(shared, &f2, &t2, &in2);
    start_agent(shared, &f3, &t3, &in3);
    let launched = format!("Async agent launched successfully. (This tool result is internal metadata.)\nagentId: {f3} (internal ID - do not mention to user.)\nThe agent is working in the background.");
    reply(shared, None, None, &t3, &launched, false);
    wait();
    // Второй: поиск и вложенный субагент.
    let (p2, a2) = (Some(t2.as_str()), Some(f2.as_str()));
    let g1 = shared.next_id("toolu");
    say(shared, p2, a2, haiku, json!([{ "type": "tool_use", "id": g1, "name": "Grep", "input": { "pattern": "parent_tool_use_id", "path": "desk-rs" } }]));
    wait();
    reply(shared, p2, a2, &g1, "desk-rs/crates/desk-claude/src/protocol.rs:115\ndesk-rs/crates/desk-claude/src/session.rs:1767\ndesk-rs/crates/desk-claude/src/transcript.rs:116", false);
    let n1 = shared.next_id("toolu");
    let in4 = json!({ "description": "Разобрать history.rs", "subagent_type": "Explore", "prompt": "Как history.rs читает сайдчейны?" });
    say(shared, p2, a2, haiku, json!([{ "type": "text", "text": "Историю отдам вложенному субагенту." }, { "type": "tool_use", "id": n1, "name": "Agent", "input": in4 }]));
    start_agent(shared, &f4, &n1, &in4);
    let (p4, a4) = (Some(n1.as_str()), Some(f4.as_str()));
    let r1 = shared.next_id("toolu");
    say(shared, p4, a4, haiku, json!([{ "type": "tool_use", "id": r1, "name": "Read", "input": { "file_path": "desk-rs/crates/desk-claude/src/history.rs" } }]));
    wait();
    reply(shared, p4, a4, &r1, "//! История прошлой сессии из транскрипта Claude Code …", false);
    let nested = "history.rs отбрасывает записи isSidechain; ленты субагентов лежат в <id>/subagents/.";
    say(shared, p4, a4, haiku, json!([{ "type": "text", "text": nested }]));
    record_meta(shared, &f4, &n1, &in4, true);
    reply(shared, p2, a2, &n1, nested, false);
    let found = "Нашла три места: protocol.rs (поле), session.rs (фильтры), transcript.rs (разбор ответа).";
    say(shared, p2, a2, haiku, json!([{ "type": "text", "text": found }]));
    record_meta(shared, &f2, &t2, &in2, true);
    reply(shared, None, None, &t2, found, false);
    wait();
    // Первый: Bash с разрешением (запрос от субагента — с agent_id).
    let (p1, a1) = (Some(t1.as_str()), Some(f1.as_str()));
    let b1 = shared.next_id("toolu");
    // `sudo` — опасное действие: спрашивает владельца и при «в рамках проекта — без вопросов» (стенд куратора).
    let bash = json!({ "command": "sudo -u ci yarn typecheck && yarn test", "description": "Проверки от пользователя ci" });
    say(shared, p1, a1, sonnet, json!([{ "type": "text", "text": "Запускаю проверки." }, { "type": "tool_use", "id": b1, "name": "Bash", "input": bash }]));
    let resp = shared.ask(json!({
        "subtype": "can_use_tool", "tool_name": "Bash", "display_name": "Bash", "input": bash, "tool_use_id": b1, "agent_id": f1,
        "description": "Проверки от пользователя ci",
        "permission_suggestions": [{ "type": "addRules", "rules": [{ "toolName": "Bash" }], "behavior": "allow", "destination": "localSettings" }]
    }));
    let allowed = resp["response"]["behavior"] == "allow";
    wait();
    reply(shared, p1, a1, &b1, if allowed { "Done in 4.2s.\nall tests passed" } else { "Отклонено владельцем" }, !allowed);
    let done = if allowed { "typecheck зелёный, тесты прошли." } else { "Проверки не запустились: владелец отклонил Bash." };
    say(shared, p1, a1, sonnet, json!([{ "type": "text", "text": done }]));
    record_meta(shared, &f1, &t1, &in1, true);
    reply(shared, None, None, &t1, done, false);
    // Фоновый заканчивает уведомлением.
    let notes = "Заметки собраны: три файла, ничего срочного.";
    say(shared, Some(&t3), Some(&f3), sonnet, json!([{ "type": "text", "text": notes }]));
    record_meta(shared, &f3, &t3, &in3, true);
    shared.send(shared.base(json!({
        "type": "system", "subtype": "task_notification", "task_id": f3, "tool_use_id": t3, "status": "completed",
        "output_file": "", "summary": "Agent \"Собрать заметки в фоне\" finished", "result": { "content": [{ "type": "text", "text": notes }] }
    })));
    let text = "Субагенты закончили: проверки прошли, места разбора найдены, заметки собраны.";
    stream_text_start(shared, "msg-final", text);
    say(shared, None, None, &main, json!([{ "type": "text", "text": text }]));
}

fn replay(shared: &Shared, path: &str) {
    let text = std::fs::read_to_string(path).expect("replay file");
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).expect("replay line");
        match v["type"].as_str() {
            Some("control_response") => {}
            Some("control_request") => {
                let id = v["request_id"].as_str().unwrap_or("").to_string();
                shared.send(v.clone());
                shared.wait(&id);
            }
            _ => shared.send(v),
        }
    }
}

fn stream_text_start(shared: &Shared, msg: &str, text: &str) {
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "id": msg } } })));
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } } })));
    let mut mid = text.len() / 2;
    while !text.is_char_boundary(mid) {
        mid += 1;
    }
    let (a, b) = text.split_at(mid);
    for part in [a, b] {
        shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": part } } })));
    }
}

/// Длинный ответ: `n` дельт по 10 мс (замеры стрима в панели).
fn stream_long(shared: &Shared, n: usize) {
    let msg = shared.next_id("msg");
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "id": msg } } })));
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } } })));
    let mut full = String::new();
    for k in 0..n {
        let part = if k % 12 == 11 { format!("слово{k}.\n\n") } else { format!("слово{k} ") };
        full.push_str(&part);
        shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": part } } })));
        std::thread::sleep(Duration::from_millis(10));
    }
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": msg, "role": "assistant", "content": [{ "type": "text", "text": full }] }
    })));
}

fn matches(matcher: &str, tool: &str) -> bool {
    match matcher.strip_suffix(".*") {
        Some(prefix) => tool.starts_with(prefix),
        None => matcher.is_empty() || matcher == tool,
    }
}

/// Отказ хуков PreToolUse для вызова, если какой-то из них отказал.
fn hook_denial(shared: &Shared, name: &str, input: &Value, tool_id: &str) -> Option<String> {
    let hooks: Vec<(String, Vec<String>)> = shared.hooks.lock().unwrap().clone();
    let mut denied = None;
    for (_, ids) in hooks.iter().filter(|(m, _)| matches(m, name)) {
        for id in ids {
            let resp = shared.ask(json!({
                "subtype": "hook_callback", "callback_id": id, "tool_use_id": tool_id,
                "input": { "session_id": shared.session_id.lock().unwrap().clone(), "transcript_path": "/dev/null", "cwd": ".", "permission_mode": "default",
                           "hook_event_name": "PreToolUse", "tool_name": name, "tool_input": input, "tool_use_id": tool_id }
            }));
            let out = &resp["response"]["hookSpecificOutput"];
            if out["permissionDecision"] == "deny" {
                denied = Some(out["permissionDecisionReason"].as_str().unwrap_or("denied by hook").to_string());
            }
        }
    }
    denied
}

/// `loop <n>`; `true` — прервали.
/// Долгий ход как у настоящей модели: текст стримом и разные вызовы Bash; true — прерван.
fn run_work(shared: &Shared, n: usize) -> bool {
    for k in 0..n {
        if shared.interrupted.load(Ordering::SeqCst) {
            return true;
        }
        let msg = shared.next_id("msg");
        let text = format!("Шаг {k}: проверяю, что изменилось, и запускаю следующую проверку.");
        stream_text_start(shared, &msg, &text);
        let tool_id = shared.next_id("toolu");
        let message = json!({ "id": msg, "role": "assistant", "model": "cursor/fake", "content": [
            { "type": "text", "text": text },
            { "type": "tool_use", "id": tool_id, "name": "Bash", "input": { "command": format!("cargo test step_{k}"), "description": format!("шаг {k}") } }
        ] });
        record(shared, None, "assistant", message.clone());
        shared.send(shared.base(json!({ "type": "assistant", "parent_tool_use_id": null, "message": message })));
        std::thread::sleep(Duration::from_millis(150));
        reply(shared, None, None, &tool_id, &format!("running 1 test\ntest step_{k} ... ok\ntest result: ok. {k} passed"), false);
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

fn run_loop(shared: &Shared, n: usize) -> bool {
    let text = "Нативные Cursor-инструменты на шлюзе недоступны — переключаюсь на сессионные. Три регрессии зелёные, main влит. Дальше импорт и полный набор проверок.";
    let command = "pwd && git status --short && git log -3 --oneline && godot --headless --path . --import";
    for k in 0..n {
        if shared.interrupted.load(Ordering::SeqCst) {
            return true;
        }
        let msg = shared.next_id("msg");
        let tool_id = shared.next_id("toolu");
        let cmd = if k % 2 == 1 { format!("{command} || true") } else { command.to_string() };
        shared.send(shared.base(json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": { "id": msg, "role": "assistant", "model": "cursor/fake", "content": [
                { "type": "text", "text": text },
                { "type": "tool_use", "id": tool_id, "name": "Bash", "input": { "command": cmd, "description": "проверки" } }
            ] }
        })));
        shared.send(shared.base(json!({
            "type": "user", "parent_tool_use_id": null,
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": "", "is_error": false }] }
        })));
        std::thread::sleep(Duration::from_millis(60));
    }
    if shared.interrupted.load(Ordering::SeqCst) {
        return true;
    }
    let tool_id = shared.next_id("toolu");
    let input = json!({ "project_id": "own", "task_id": "t1", "message": "Стоп" });
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": shared.next_id("msg"), "role": "assistant", "content": [{ "type": "tool_use", "id": tool_id, "name": "mcp__slvs__send_to_task", "input": input }] }
    })));
    let (is_error, result) = match hook_denial(shared, "mcp__slvs__send_to_task", &input, &tool_id) {
        Some(reason) => (true, reason),
        None => (false, "sent".to_string()),
    };
    shared.send(shared.base(json!({
        "type": "user", "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": result, "is_error": is_error }] }
    })));
    false
}

/// `rm -rf <путь>` под проверкой безопасности CLI (см. `rm` в описании сценариев).
fn run_rm(shared: &Shared, path: &str) {
    *shared.last_rm.lock().unwrap() = Some(path.to_string());
    let (msg, tool_id) = (shared.next_id("msg"), shared.next_id("toolu"));
    let input = json!({ "command": format!("rm -rf {path}"), "description": "Delete the folder" });
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": msg, "role": "assistant", "content": [{ "type": "tool_use", "id": tool_id, "name": "Bash", "input": input }] }
    })));
    let reason = format!("Dangerous rm operation on working directory or its ancestor: {path}");
    let (is_error, result) = if shared.mode.lock().unwrap().as_str() == "auto" {
        shared.send(shared.base(json!({
            "type": "system", "subtype": "permission_denied", "tool_name": "Bash", "tool_use_id": tool_id,
            "decision_reason_type": "safetyCheck", "decision_reason": reason,
            "message": "Permission for this command was denied by a built-in Claude Code safety check, not by the user."
        })));
        (true, "Permission for this command was denied by a built-in Claude Code safety check, not by the user.".to_string())
    } else {
        let id = shared.next_id("req");
        shared.send(json!({ "type": "control_request", "request_id": id, "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "display_name": "Bash", "input": input, "tool_use_id": tool_id,
            "decision_reason": reason
        } }));
        let resp = shared.wait(&id);
        if resp["response"]["behavior"] == "allow" {
            let p = std::path::Path::new(path);
            let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            *shared.last_rm.lock().unwrap() = None;
            (false, String::new())
        } else {
            (true, resp["response"]["message"].as_str().unwrap_or("denied").to_string())
        }
    };
    shared.send(shared.base(json!({
        "type": "user", "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": result, "is_error": is_error }] }
    })));
    let msg2 = shared.next_id("msg");
    let reply = if is_error { "rm blocked" } else { "rm done" };
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": msg2, "role": "assistant", "content": [{ "type": "text", "text": reply }] }
    })));
}

fn run_tool(shared: &Shared, name: &str, input: Value, cancel: bool) {
    let msg = shared.next_id("msg");
    let tool_id = shared.next_id("toolu");
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "message_start", "message": { "id": msg } } })));
    shared.send(shared.base(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": { "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": tool_id, "name": name, "input": {} } } })));
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": msg, "role": "assistant", "content": [{ "type": "tool_use", "id": tool_id, "name": name, "input": input }] }
    })));

    let denied = hook_denial(shared, name, &input, &tool_id);

    // Авто-режим: классификатора у поддельного CLI нет — отказ «временно недоступен», как у настоящего
    // при упавшей модели-классификаторе, без can_use_tool.
    let auto = shared.mode.lock().unwrap().as_str() == "auto";
    let (is_error, result) = if let Some(reason) = denied {
        (true, reason)
    } else if auto {
        let msg = format!(
            "claude-opus-5 is temporarily unavailable (timed out), so auto mode cannot determine the safety of {name} right now. Wait a moment and then try this action again."
        );
        shared.send(shared.base(json!({
            "type": "system", "subtype": "permission_denied", "tool_name": name, "tool_use_id": tool_id,
            "decision_reason_type": "classifier", "message": msg
        })));
        (true, msg)
    } else {
        let req = json!({
            "subtype": "can_use_tool", "tool_name": name, "display_name": name, "input": input, "tool_use_id": tool_id,
            "description": "fake tool call", "decision_reason": "fake reason",
            "permission_suggestions": [{ "type": "addRules", "rules": [{ "toolName": name }], "behavior": "allow", "destination": "localSettings" }]
        });
        let id = shared.next_id("req");
        shared.send(json!({ "type": "control_request", "request_id": id, "request": req }));
        if cancel {
            std::thread::sleep(Duration::from_millis(50));
            shared.send(json!({ "type": "control_cancel_request", "request_id": id }));
        }
        let resp = shared.wait(&id);
        let r = &resp["response"];
        if r["behavior"] == "allow" {
            (false, format!("ran {}", r["updatedInput"]))
        } else {
            (true, r["message"].as_str().unwrap_or("denied").to_string())
        }
    };
    shared.send(shared.base(json!({
        "type": "user", "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": tool_id, "content": result, "is_error": is_error }] }
    })));
    let msg2 = shared.next_id("msg");
    shared.send(shared.base(json!({
        "type": "assistant", "parent_tool_use_id": null,
        "message": { "id": msg2, "role": "assistant", "content": [{ "type": "text", "text": "done" }] }
    })));
}
