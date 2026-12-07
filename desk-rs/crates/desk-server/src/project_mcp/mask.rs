//! Подстановки `${env:ИМЯ}` и скрытие секретов в определениях серверов.

use std::sync::OnceLock;

use super::*;

// ---------- подстановки и секреты ----------

/// Имена переменных из `${env:ИМЯ}`, `${ИМЯ}`, `${ИМЯ:-…}` во всех строках определения.
pub fn refs_of(def: &Value) -> Vec<String> {
    let mut missing = Vec::new();
    let home = PathBuf::new();
    let none = |_: &str| None;
    let ctx = cursor::Ctx { home: &home, workspace: None, lookup: &none };
    walk_strings(def, &mut |s| {
        cursor::interpolate(s, &ctx, &mut missing);
    });
    missing
}

pub(super) fn walk_strings(v: &Value, f: &mut dyn FnMut(&str)) {
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|x| walk_strings(x, f)),
        Value::Object(m) => m.values().for_each(|x| walk_strings(x, f)),
        _ => {}
    }
}

pub(super) fn map_strings(v: &mut Value, f: &mut dyn FnMut(&str) -> String) {
    match v {
        Value::String(s) => *s = f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| map_strings(x, f)),
        Value::Object(m) => m.values_mut().for_each(|x| map_strings(x, f)),
        _ => {}
    }
}

const SECRETISH: [&str; 15] = ["token", "secret", "password", "passwd", "pass", "pwd", "key", "auth", "dsn", "credential", "cookie", "session", "bearer", "private", "signature"];

fn secretish(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    SECRETISH.iter().any(|s| k.contains(s))
}

/// Похоже на ключ или токен: длинная строка без пробелов и `/`, буквы и цифры вперемешку.
fn looks_token(s: &str) -> bool {
    let s = s.trim();
    s.len() >= 20 && !s.contains(' ') && !s.starts_with('/') && !s.starts_with('~') && s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_alphabetic())
}

const MASK: &str = "•••";

fn strip_refs(s: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\$\{[^}]*\}").expect("regex"));
    re.replace_all(s, "").into_owned()
}

/// URL без пароля и секретных параметров.
pub(super) fn mask_url(s: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"://[^/\s:@]+:[^@\s/]+@").expect("regex"));
    let s = re.replace_all(s, format!("://{MASK}@").as_str()).into_owned();
    let Some((base, query)) = s.split_once('?') else { return s };
    let q: Vec<String> = query
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if (secretish(k) || looks_token(v)) && !v.starts_with("${") => format!("{k}={MASK}"),
            _ => kv.to_string(),
        })
        .collect();
    format!("{base}?{}", q.join("&"))
}

/// Значение переменной или заголовка для показа: `${env:ИМЯ}` видно, остальное — если явно не секрет.
fn mask_value(key: &str, v: &str) -> String {
    let rest = strip_refs(v);
    if rest.trim().is_empty() {
        return v.to_string();
    }
    if key == "PATH" {
        return v.to_string();
    }
    if v.contains("://") {
        return mask_url(v);
    }
    let short = rest.trim().len() <= 10 && !rest.contains(':');
    if !secretish(key) && !looks_token(&rest) && (short || matches!(v, "true" | "false")) {
        return v.to_string();
    }
    // «Bearer ${env:TOKEN}» — слово перед подстановкой не секрет.
    if v != rest && rest.trim().len() <= 10 && !looks_token(&rest) {
        return v.to_string();
    }
    MASK.into()
}

/// Аргументы для показа: значения после секретных флагов, `--token=…`, URL с паролем, длинные токены.
fn mask_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut hide_next = false;
    for a in args {
        if hide_next {
            hide_next = false;
            out.push(if strip_refs(a).trim().is_empty() { a.clone() } else { MASK.into() });
            continue;
        }
        if let Some((k, v)) = a.split_once('=').filter(|(k, _)| k.starts_with('-') || k.chars().all(|c| c.is_ascii_uppercase() || c == '_')) {
            out.push(format!("{k}={}", mask_value(k.trim_start_matches('-'), v)));
            continue;
        }
        if a.starts_with('-') && secretish(a) {
            hide_next = true;
            out.push(a.clone());
            continue;
        }
        if a.contains("://") {
            out.push(mask_url(a));
        } else if looks_token(&strip_refs(a)) {
            out.push(MASK.into());
        } else {
            out.push(a.clone());
        }
    }
    out
}

pub(super) fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

pub(super) fn vars_of(v: Option<&Value>) -> Vec<VarView> {
    v.and_then(Value::as_object)
        .map(|m| m.iter().map(|(k, val)| VarView { name: k.clone(), value: mask_value(k, val.as_str().unwrap_or("")) }).collect())
        .unwrap_or_default()
}

/// Определение со скрытыми секретами (карточка владельцу, ответы куратору).
pub fn mask_def(def: &Value) -> Value {
    let mut out = Map::new();
    if let Some(c) = def.get("command").and_then(Value::as_str) {
        out.insert("command".into(), json!(c));
        out.insert("args".into(), json!(mask_args(&str_list(def.get("args")))));
    }
    if let Some(t) = def.get("type").and_then(Value::as_str) {
        out.insert("type".into(), json!(t));
    }
    if let Some(u) = def.get("url").and_then(Value::as_str) {
        out.insert("url".into(), json!(mask_url(u)));
    }
    for key in ["env", "headers"] {
        if let Some(m) = def.get(key).and_then(Value::as_object) {
            let masked: Map<String, Value> = m.iter().map(|(k, v)| (k.clone(), json!(mask_value(k, v.as_str().unwrap_or(""))))).collect();
            out.insert(key.into(), Value::Object(masked));
        }
    }
    Value::Object(out)
}

/// Все значения-секреты определения (для вырезания из ошибок).
pub(super) fn secret_values(def: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["env", "headers"] {
        if let Some(m) = def.get(key).and_then(Value::as_object) {
            out.extend(m.iter().filter(|(k, _)| *k != "PATH").filter_map(|(_, v)| v.as_str()).filter(|v| v.len() >= 4).map(String::from));
        }
    }
    for a in str_list(def.get("args")) {
        let v = a.split_once('=').map(|(_, v)| v.to_string()).unwrap_or(a);
        if v.len() >= 6 {
            out.push(v);
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}
