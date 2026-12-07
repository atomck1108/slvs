//! Определения MCP из Cursor и подстановки: любой источник → строгий формат Claude Code.
//!
//! Cursor (`~/.cursor/mcp.json`, `<папка>/.cursor/mcp.json`): `{"mcpServers": {имя: {command,args,env,envFile} |
//! {url|serverUrl, headers, type: "streamable-http"|"http"|"sse"}}}`, подстановки `${env:ИМЯ}`, `${userHome}`,
//! `${workspaceFolder}`, `${workspaceFolderBasename}`, `${pathSeparator}`/`${/}`. Claude Code: `${ИМЯ}` и
//! `${ИМЯ:-по умолчанию}`. VS Code-формат (`servers`) тоже читается.
//!
//! Подстановки раскрываются при импорте (keys.env, процесс, входная оболочка): из меню KDE переменных
//! `.zshrc` у CLI нет, и `${GITLAB_TOKEN}` в конфиге не раскрылся бы. Значения попадают только в `<id>-prod.json` (0600).
//! Лишние ключи (`disabled`, `autoApprove`, `timeout`…) убираются: CLI с ними может отвергнуть весь `--mcp-config`.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Контекст подстановок.
pub struct Ctx<'a> {
    pub home: &'a Path,
    /// Папка рабочей области (для `.cursor/mcp.json` и `.mcp.json` в репозитории).
    pub workspace: Option<&'a Path>,
    pub lookup: &'a dyn Fn(&str) -> Option<String>,
}

/// Серверы файла: `mcpServers` (Cursor, Claude) или `servers` (VS Code), или `mcp.servers` (settings.json).
pub fn servers_of(v: &Value) -> Vec<(String, Value)> {
    let map = v
        .get("mcpServers")
        .and_then(Value::as_object)
        .or_else(|| v.get("servers").and_then(Value::as_object))
        .or_else(|| v.get("mcp").and_then(|m| m.get("servers")).and_then(Value::as_object));
    map.map(|m| m.iter().filter(|(_, d)| d.is_object()).map(|(k, d)| (k.clone(), d.clone())).collect()).unwrap_or_default()
}

/// JSON с комментариями `//`, `/* */` и запятыми перед `}`/`]` (так пишут Cursor и VS Code).
pub fn strip_jsonc(text: &str) -> String {
    strip_trailing_commas(&strip_comments(text))
}

/// Обход вне строк: `f(символы, позиция, вывод)` возвращает, сколько символов съедено (0 — обычный символ).
fn outside_strings(text: &str, mut f: impl FnMut(&[char], usize, &mut String) -> usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            in_str = c != '"';
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        let used = f(&chars, i, &mut out);
        if used == 0 {
            out.push(c);
            i += 1;
        } else {
            i += used;
        }
    }
    out
}

fn strip_comments(text: &str) -> String {
    outside_strings(text, |chars, i, _| {
        if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            chars[i..].iter().position(|c| *c == '\n').unwrap_or(chars.len() - i)
        } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            (2..chars.len() - i).find(|k| chars[i + k - 1] == '*' && chars[i + k] == '/' && *k > 2).map(|k| k + 1).unwrap_or(chars.len() - i)
        } else {
            0
        }
    })
}

fn strip_trailing_commas(text: &str) -> String {
    outside_strings(text, |chars, i, _| {
        if chars[i] != ',' {
            return 0;
        }
        let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
        usize::from(matches!(next, Some('}') | Some(']')))
    })
}

/// Прочитать JSON, а не вышло — JSONC.
pub fn read_lenient(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok().or_else(|| serde_json::from_str(&strip_jsonc(&text)).ok())
}

/// Подстановки в строке. Не найденные переменные остаются как `${ИМЯ}` (CLI попробует сам) и попадают в `missing`.
pub fn interpolate(s: &str, ctx: &Ctx, missing: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    if let Some(r) = rest.strip_prefix("~/") {
        out.push_str(&ctx.home.to_string_lossy());
        out.push('/');
        rest = r;
    }
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let expr = &after[..end];
        rest = &after[end + 1..];
        let ws = ctx.workspace.map(|w| w.to_string_lossy().into_owned());
        let value = match expr {
            "userHome" => Some(ctx.home.to_string_lossy().into_owned()),
            "workspaceFolder" | "workspaceRoot" => ws.clone(),
            "workspaceFolderBasename" => ctx.workspace.and_then(|w| w.file_name()).map(|n| n.to_string_lossy().into_owned()),
            "pathSeparator" | "/" => Some(std::path::MAIN_SEPARATOR.to_string()),
            _ => {
                let (name, default) = match expr.strip_prefix("env:") {
                    Some(n) => (n, None),
                    None => match expr.split_once(":-") {
                        Some((n, d)) => (n, Some(d)),
                        None => (expr, None),
                    },
                };
                if !is_var_name(name) {
                    out.push_str("${");
                    out.push_str(expr);
                    out.push('}');
                    continue;
                }
                match (ctx.lookup)(name).or_else(|| default.map(String::from)) {
                    Some(v) => Some(v),
                    None => {
                        if !missing.iter().any(|m| m == name) {
                            missing.push(name.to_string());
                        }
                        Some(format!("${{{name}}}"))
                    }
                }
            }
        };
        match value {
            Some(v) => out.push_str(&v),
            None => {
                out.push_str("${");
                out.push_str(expr);
                out.push('}');
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_var_name(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Итог приведения определения.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    pub def: Value,
    pub notes: Vec<String>,
    /// Переменные из подстановок, которых не нашлось нигде (только имена).
    pub missing: Vec<String>,
}

const KEEP: &[&str] = &["type", "command", "args", "env", "url", "headers", "headersHelper", "oauth"];

/// Определение → строгий формат Claude Code. `None` — сервер выключен в Cursor (`"disabled": true`).
pub fn normalize(def: &Value, ctx: &Ctx) -> Option<Normalized> {
    if def.get("disabled").and_then(Value::as_bool) == Some(true) || def.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let mut missing = Vec::new();
    let mut notes = Vec::new();
    let mut out = Map::new();
    let s = |v: &Value, missing: &mut Vec<String>| v.as_str().map(|x| interpolate(x, ctx, missing));
    let url = def.get("url").or_else(|| def.get("serverUrl")).and_then(|v| s(v, &mut missing));
    let dropped: Vec<&str> = def
        .as_object()
        .map(|m| m.keys().map(String::as_str).filter(|k| !KEEP.contains(k) && !matches!(*k, "serverUrl" | "envFile" | "transport")).collect())
        .unwrap_or_default();
    if let Some(url) = url {
        let t = def.get("type").or_else(|| def.get("transport")).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        let t = if t == "sse" { "sse" } else { "http" };
        out.insert("type".into(), Value::String(t.into()));
        out.insert("url".into(), Value::String(url));
        if let Some(h) = def.get("headers").and_then(Value::as_object) {
            let headers: Map<String, Value> = h.iter().filter_map(|(k, v)| s(v, &mut missing).map(|x| (k.clone(), Value::String(x)))).collect();
            if !headers.is_empty() {
                out.insert("headers".into(), Value::Object(headers));
            }
        }
        for k in ["headersHelper", "oauth"] {
            if let Some(v) = def.get(k) {
                out.insert(k.into(), v.clone());
            }
        }
    } else if let Some(cmd) = def.get("command").and_then(|v| s(v, &mut missing)) {
        out.insert("command".into(), Value::String(cmd));
        if let Some(args) = def.get("args").and_then(Value::as_array) {
            let args: Vec<Value> = args.iter().map(|a| s(a, &mut missing).map(Value::String).unwrap_or_else(|| a.clone())).collect();
            out.insert("args".into(), Value::Array(args));
        }
        let mut env = Map::new();
        if let Some(file) = def.get("envFile").and_then(|v| s(v, &mut missing)) {
            let p = PathBuf::from(&file);
            let p = if p.is_absolute() { p } else { ctx.workspace.unwrap_or(ctx.home).join(p) };
            if p.is_file() {
                for (k, v) in desk_claude::cliproxy::parse_env_file(&p) {
                    env.insert(k, Value::String(v));
                }
            } else {
                notes.push(format!("Нет envFile {} — переменные из него не взяты.", p.display()));
            }
        }
        if let Some(e) = def.get("env").and_then(Value::as_object) {
            for (k, v) in e {
                let v = match v {
                    Value::String(x) => Value::String(interpolate(x, ctx, &mut missing)),
                    Value::Number(_) | Value::Bool(_) => Value::String(v.to_string()),
                    _ => continue,
                };
                env.insert(k.clone(), v);
            }
        }
        if !env.is_empty() {
            out.insert("env".into(), Value::Object(env));
        }
    } else {
        return Some(Normalized { def: def.clone(), notes: vec!["Нет ни command, ни url — сервер не запустится.".into()], missing });
    }
    if !dropped.is_empty() {
        notes.push(format!("Убрано (CLI Claude этого не знает): {}.", dropped.join(", ")));
    }
    if !missing.is_empty() {
        notes.push(format!(
            "Не найдены переменные {}: положите их в ~/.config/slvs/keys.env (или в окружение) и нажмите «Импортировать».",
            missing.join(", ")
        ));
    }
    Some(Normalized { def: Value::Object(out), notes, missing })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn with_ctx<T>(vars: &[(&str, &str)], ws: Option<&Path>, f: impl FnOnce(&Ctx) -> T) -> T {
        let map: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let lookup = move |k: &str| map.get(k).cloned();
        let ctx = Ctx { home: Path::new("/home/u"), workspace: ws, lookup: &lookup };
        f(&ctx)
    }

    #[test]
    fn interpolates_cursor_and_claude_syntax() {
        with_ctx(&[("TOKEN", "t0k")], Some(Path::new("/w/server")), |ctx| {
            let mut missing = vec![];
            assert_eq!(interpolate("Bearer ${env:TOKEN}", ctx, &mut missing), "Bearer t0k");
            assert_eq!(interpolate("${TOKEN}-${NOPE:-dflt}", ctx, &mut missing), "t0k-dflt");
            assert_eq!(interpolate("${workspaceFolder}/x ${workspaceFolderBasename}", ctx, &mut missing), "/w/server/x server");
            assert_eq!(interpolate("${userHome}${/}a", ctx, &mut missing), "/home/u/a");
            assert_eq!(interpolate("~/bin/run", ctx, &mut missing), "/home/u/bin/run");
            assert!(missing.is_empty());
            assert_eq!(interpolate("${env:GONE} ${weird thing}", ctx, &mut missing), "${GONE} ${weird thing}");
            assert_eq!(missing, vec!["GONE"]);
        });
    }

    #[test]
    fn normalizes_stdio_and_http() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(".env.mcp"), "FROM_FILE=1\nGITLAB_PERSONAL_ACCESS_TOKEN=file\n").unwrap();
        with_ctx(&[("GL", "glpat-x")], Some(tmp.path()), |ctx| {
            let stdio = json!({"command": "npx", "args": ["-y", "@zereight/mcp-gitlab"], "envFile": ".env.mcp",
                "env": {"GITLAB_PERSONAL_ACCESS_TOKEN": "${env:GL}", "PORT": 5}, "disabled": false, "autoApprove": ["x"]});
            let n = normalize(&stdio, ctx).unwrap();
            assert_eq!(n.def["command"], "npx");
            assert_eq!(n.def["env"]["GITLAB_PERSONAL_ACCESS_TOKEN"], "glpat-x", "env файла перекрыт env определения");
            assert_eq!(n.def["env"]["FROM_FILE"], "1");
            assert_eq!(n.def["env"]["PORT"], "5");
            assert!(n.def.get("disabled").is_none() && n.def.get("autoApprove").is_none());
            assert!(n.notes.iter().any(|x| x.contains("autoApprove")));
            let http = json!({"url": "https://mcp.example/mcp", "type": "streamable-http", "headers": {"Authorization": "Bearer ${env:GL}"}});
            let n = normalize(&http, ctx).unwrap();
            assert_eq!(n.def, json!({"type": "http", "url": "https://mcp.example/mcp", "headers": {"Authorization": "Bearer glpat-x"}}));
            let sse = json!({"serverUrl": "https://s.example/sse", "transport": "sse"});
            assert_eq!(normalize(&sse, ctx).unwrap().def["type"], "sse");
            let plain = json!({"url": "https://p.example/mcp"});
            assert_eq!(normalize(&plain, ctx).unwrap().def["type"], "http");
            assert!(normalize(&json!({"command": "x", "disabled": true}), ctx).is_none());
            let miss = normalize(&json!({"command": "x", "env": {"K": "${env:NOT_SET}"}}), ctx).unwrap();
            assert_eq!(miss.missing, vec!["NOT_SET"]);
            assert!(miss.notes.iter().any(|n| n.contains("NOT_SET") && n.contains("keys.env")));
        });
    }

    #[test]
    fn reads_jsonc_and_server_lists() {
        let text = "{\n // комментарий\n \"mcpServers\": {\"a\": {\"command\": \"x\", \"args\": [\"http://h//p\",],}, /* b */ },\n}";
        let v: Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        let s = servers_of(&v);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].1["args"][0], "http://h//p", "// внутри строки не комментарий");
        assert_eq!(servers_of(&json!({"servers": {"b": {"url": "u"}}}))[0].0, "b");
        assert_eq!(servers_of(&json!({"mcp": {"servers": {"c": {"command": "c"}}}}))[0].0, "c");
    }
}
