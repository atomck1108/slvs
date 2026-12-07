use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::*;

pub(super) fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub(super) fn str_list(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
}

pub(super) fn string_map(v: Option<&Value>) -> BTreeMap<String, Vec<String>> {
    v.and_then(Value::as_object)
        .map(|o| o.iter().map(|(k, x)| (k.clone(), str_list(Some(x)).unwrap_or_default())).collect())
        .unwrap_or_default()
}

pub(super) fn dedup(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in list {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

pub(super) fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

pub(super) fn is_harness(dir: &Path) -> bool {
    dir.join("harness.yaml").exists() && dir.join("AGENTS.md").exists()
}

/// Часть волта проекта: первая папка пути заметок («Acme/задачи» → <волт>/Acme).
pub fn vault_scope(vault_path: &str, dir: Option<&str>) -> String {
    let top = dir.unwrap_or("").split(['/', '\\']).find(|s| !s.is_empty());
    match top {
        Some(t) => path_string(&Path::new(vault_path).join(t)),
        None => vault_path.to_string(),
    }
}

pub(super) fn parse_port(v: Option<String>, fallback: Option<&Value>, default: u16) -> u16 {
    if let Some(s) = v {
        return s.trim().parse().unwrap_or(default);
    }
    fallback.and_then(Value::as_u64).map(|n| n as u16).unwrap_or(default)
}
