//! Правка `config.yaml` CLIProxy построчно: меняется только значение нужного ключа, комментарии,
//! порядок и незнакомые ключи остаются как были. Чтение — через `serde_yaml` (надёжно для любых
//! форм записи), запись — здесь. Поддерживаются обе раскладки конфига: старая плоская
//! (`port`, `auth-dir`, `api-keys: [...]`) и v8 (`server.port`, `oauth.auth-dir`, `access.api-keys`).

use anyhow::{anyhow, bail, Context};
use serde_yaml::Value;

/// Строка файла: отступ и ключ (если это `ключ:`).
struct Line {
    indent: usize,
    key: Option<String>,
    /// Пустая или комментарий: границ блоков не задаёт.
    blank: bool,
    /// `- …` — элемент списка.
    item: bool,
}

fn parse_line(text: &str) -> Line {
    let trimmed = text.trim_start();
    let indent = text.len() - trimmed.len();
    let blank = trimmed.is_empty() || trimmed.starts_with('#');
    let item = trimmed.starts_with("- ") || trimmed == "-";
    let key = if blank || item { None } else { key_of(trimmed) };
    Line { indent, key, blank, item }
}

/// `ключ:` в начале строки (ключ без кавычек или в кавычках).
fn key_of(trimmed: &str) -> Option<String> {
    if let Some(rest) = trimmed.strip_prefix('"').or_else(|| trimmed.strip_prefix('\'')) {
        let q = trimmed.as_bytes()[0] as char;
        let end = rest.find(q)?;
        let after = &rest[end + 1..];
        return after.starts_with(':').then(|| rest[..end].to_string());
    }
    let colon = trimmed.find(':')?;
    let key = &trimmed[..colon];
    let after = &trimmed[colon + 1..];
    if key.is_empty() || key.contains(' ') || key.contains('#') || !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    Some(key.to_string())
}

pub struct Doc {
    lines: Vec<String>,
    trailing_newline: bool,
    /// Файл с переводами строк Windows (`\r\n`): строки хранятся без `\r`, запись — тем же видом.
    crlf: bool,
    /// BOM в начале (Блокнот Windows): снимается при разборе, возвращается при записи.
    bom: bool,
}

impl Doc {
    pub fn parse(text: &str) -> Doc {
        let (bom, text) = match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let crlf = text.contains("\r\n");
        let trailing_newline = text.ends_with('\n') || text.is_empty();
        let body = text.strip_suffix('\n').unwrap_or(text);
        let body = if crlf { body.strip_suffix('\r').unwrap_or(body) } else { body };
        let lines = if body.is_empty() && text.is_empty() {
            vec![]
        } else {
            body.split('\n').map(|l| if crlf { l.strip_suffix('\r').unwrap_or(l) } else { l }.to_string()).collect()
        };
        Doc { lines, trailing_newline, crlf, bom }
    }

    pub fn text(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut s = self.lines.join(eol);
        if self.trailing_newline && !s.is_empty() {
            s.push_str(eol);
        }
        if self.bom {
            s.insert(0, '\u{feff}');
        }
        s
    }

    /// Конец блока строки `at` (с отступом `indent`): первая значимая строка с отступом не больше.
    fn block_end(&self, at: usize, indent: usize) -> usize {
        let mut end = at + 1;
        for (i, raw) in self.lines.iter().enumerate().skip(at + 1) {
            let l = parse_line(raw);
            if l.blank {
                continue;
            }
            // `- элемент` на том же отступе, что и ключ, — часть его блока (так пишут списки).
            if l.indent < indent || (l.indent == indent && !l.item) {
                break;
            }
            end = i + 1;
        }
        end
    }

    /// Строка ключа по пути (`["server", "port"]`).
    fn find(&self, path: &[&str]) -> Option<usize> {
        let (mut from, mut to, mut parent_indent) = (0usize, self.lines.len(), None::<usize>);
        let mut found = None;
        for seg in path {
            let mut child_indent = None;
            found = None;
            for (i, line) in self.lines.iter().enumerate().take(to).skip(from) {
                let l = parse_line(line);
                if l.blank || l.item {
                    continue;
                }
                if parent_indent.is_some_and(|p| l.indent <= p) {
                    break;
                }
                let ci = *child_indent.get_or_insert(l.indent);
                if l.indent != ci {
                    continue;
                }
                if l.key.as_deref() == Some(seg) {
                    found = Some(i);
                    break;
                }
            }
            let at = found?;
            let ind = parse_line(&self.lines[at]).indent;
            from = at + 1;
            to = self.block_end(at, ind);
            parent_indent = Some(ind);
        }
        found
    }

    pub fn has(&self, path: &[&str]) -> bool {
        self.find(path).is_some()
    }

    /// Отступ детей блока строки `at` (по первому ребёнку) или `indent + 2`.
    fn child_indent(&self, at: Option<usize>) -> usize {
        let Some(at) = at else { return 0 };
        let ind = parse_line(&self.lines[at]).indent;
        let end = self.block_end(at, ind);
        self.lines[at + 1..end].iter().map(|r| parse_line(r)).find(|l| !l.blank && !l.item).map(|l| l.indent).unwrap_or(ind + 2)
    }

    /// Задать скаляр (`value` — уже в записи YAML). Нет ключа — дописывается в конец родителя.
    pub fn set_scalar(&mut self, path: &[&str], value: &str) -> anyhow::Result<()> {
        if let Some(at) = self.find(path) {
            let line = self.lines[at].clone();
            let colon = value_start(&line).ok_or_else(|| anyhow!("не разобрать строку «{}»", line.trim()))?;
            let rest = &line[colon..];
            let comment = comment_of(rest);
            let old_value = rest[..rest.len() - comment.len()].trim();
            if old_value.is_empty() && self.block_end(at, parse_line(&line).indent) > at + 1 {
                bail!("{} — это раздел, а не значение", path.join("."));
            }
            let sep = if comment.is_empty() { "" } else { " " };
            self.lines[at] = format!("{} {value}{sep}{}", &line[..colon], comment.trim_start());
            return Ok(());
        }
        self.insert(path, &[format!("{}: {value}", path[path.len() - 1])])
    }

    /// Вставить строки `tail` (первая — `ключ: …`) по пути, создав недостающих родителей.
    fn insert(&mut self, path: &[&str], tail: &[String]) -> anyhow::Result<()> {
        let mut depth = path.len() - 1;
        let mut parent = None;
        while depth > 0 {
            if let Some(at) = self.find(&path[..depth]) {
                parent = Some(at);
                break;
            }
            depth -= 1;
        }
        if let Some(at) = parent {
            let l = parse_line(&self.lines[at]);
            let rest = &self.lines[at][value_start(&self.lines[at]).unwrap_or(self.lines[at].len())..];
            let v = rest[..rest.len() - comment_of(rest).len()].trim();
            if !v.is_empty() {
                bail!("{} — значение, а не раздел", path[..depth].join("."));
            }
            let _ = l;
        }
        let base = self.child_indent(parent);
        let mut out = Vec::new();
        for (k, seg) in path[depth..path.len() - 1].iter().enumerate() {
            out.push(format!("{}{seg}:", " ".repeat(base + 2 * k)));
        }
        let ind = base + 2 * (path.len() - 1 - depth);
        for (i, t) in tail.iter().enumerate() {
            // Первая строка — ключ, остальные (элементы списка) уже с относительным отступом.
            let _ = i;
            out.push(format!("{}{t}", " ".repeat(ind)));
        }
        let pos = match parent {
            Some(at) => {
                let end = self.block_end(at, parse_line(&self.lines[at]).indent);
                // После последней значимой строки блока, а не после хвостовых комментариев.
                (at + 1..end).rev().find(|&i| !parse_line(&self.lines[i]).blank).map(|i| i + 1).unwrap_or(at + 1)
            }
            None => self.lines.len(),
        };
        for (i, l) in out.into_iter().enumerate() {
            self.lines.insert(pos + i, l);
        }
        Ok(())
    }

    /// Заменить список строк (`ключ:` + `- элемент`). Комментарии внутри списка сохраняются.
    pub fn set_list(&mut self, path: &[&str], items: &[String]) -> anyhow::Result<()> {
        let rendered: Vec<String> = items.iter().map(|s| quote(s)).collect();
        let Some(at) = self.find(path) else {
            let mut tail = vec![format!("{}:", path[path.len() - 1])];
            tail.extend(rendered.iter().map(|v| format!("  - {v}")));
            return self.insert(path, &tail);
        };
        let line = self.lines[at].clone();
        let ind = parse_line(&line).indent;
        let colon = value_start(&line).ok_or_else(|| anyhow!("не разобрать строку «{}»", line.trim()))?;
        let rest = &line[colon..];
        let comment = comment_of(rest).trim_start().to_string();
        let inline = rest[..rest.len() - comment_of(rest).len()].trim().to_string();
        let end = self.block_end(at, ind);
        // Отступ элементов — как был, иначе на 2 глубже ключа.
        let mut item_indent = None;
        let mut keep = Vec::new();
        for raw in &self.lines[at + 1..end] {
            let l = parse_line(raw);
            if l.item {
                item_indent.get_or_insert(l.indent);
                if raw.trim_start().trim_start_matches('-').trim_start().ends_with(':') || raw.contains(": ") {
                    bail!("{} — список не из строк, правьте его вручную", path.join("."));
                }
            } else if l.blank {
                keep.push(raw.clone());
            } else {
                bail!("{} — не список строк", path.join("."));
            }
        }
        if !inline.is_empty() && !inline.starts_with('[') {
            bail!("{} — не список", path.join("."));
        }
        let ii = item_indent.unwrap_or(ind + 2);
        let mut new = vec![format!("{}{}:{}{}", &line[..ind], &line[ind..colon - 1], if comment.is_empty() { "" } else { " " }, comment)];
        new.extend(rendered.iter().map(|v| format!("{}- {v}", " ".repeat(ii))));
        new.extend(keep);
        self.lines.splice(at..end, new);
        Ok(())
    }
}

/// Позиция сразу после `:` ключа.
fn value_start(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    let off = line.len() - trimmed.len();
    if trimmed.starts_with(['"', '\'']) {
        let q = trimmed.as_bytes()[0] as char;
        let end = trimmed[1..].find(q)? + 1;
        return trimmed[end + 1..].starts_with(':').then_some(off + end + 2);
    }
    trimmed.find(':').map(|c| off + c + 1)
}

/// Хвостовой комментарий значения (` # …`) с ведущими пробелами; кавычки учитываются.
fn comment_of(rest: &str) -> &str {
    let (mut in_s, mut in_d) = (false, false);
    let b = rest.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'\'' if !in_d => in_s = !in_s,
            b'"' if !in_s => in_d = !in_d,
            b'#' if !in_s && !in_d && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') => {
                let start = rest[..i].trim_end().len();
                return &rest[start..];
            }
            _ => {}
        }
    }
    ""
}

/// Строка YAML в двойных кавычках (экранирование как в JSON — подмножество YAML).
pub fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Значение по пути в разобранном конфиге.
pub fn get<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path {
        cur = cur.as_mapping()?.get(Value::String((*seg).to_string()))?;
    }
    Some(cur)
}

pub fn parse(text: &str) -> anyhow::Result<Value> {
    if text.trim().is_empty() {
        return Ok(Value::Mapping(Default::default()));
    }
    serde_yaml::from_str(text).context("config.yaml не разбирается как YAML")
}

// ---------- поля формы ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Str,
    Int,
    Bool,
}

/// Поле формы: ключ API, путь в v8 и в старой раскладке.
pub struct Field {
    pub id: &'static str,
    pub v8: &'static [&'static str],
    pub legacy: &'static [&'static str],
    pub kind: Kind,
}

pub const FIELDS: &[Field] = &[
    Field { id: "host", v8: &["server", "host"], legacy: &["host"], kind: Kind::Str },
    Field { id: "port", v8: &["server", "port"], legacy: &["port"], kind: Kind::Int },
    Field { id: "authDir", v8: &["oauth", "auth-dir"], legacy: &["auth-dir"], kind: Kind::Str },
    Field { id: "debug", v8: &["observability", "logs", "debug"], legacy: &["debug"], kind: Kind::Bool },
    Field { id: "loggingToFile", v8: &["observability", "logs", "logging-to-file"], legacy: &["logging-to-file"], kind: Kind::Bool },
    Field { id: "requestLog", v8: &["observability", "logs", "request-log"], legacy: &["request-log"], kind: Kind::Bool },
    Field { id: "requestRetry", v8: &["routing", "retry", "request-retry"], legacy: &["request-retry"], kind: Kind::Int },
    Field { id: "maxRetryInterval", v8: &["routing", "retry", "max-retry-interval"], legacy: &["max-retry-interval"], kind: Kind::Int },
    Field { id: "proxyUrl", v8: &["requests", "proxy-url"], legacy: &["proxy-url"], kind: Kind::Str },
    Field { id: "routingStrategy", v8: &["routing", "strategy"], legacy: &["routing", "strategy"], kind: Kind::Str },
    Field { id: "allowRemote", v8: &["management", "allow-remote"], legacy: &["remote-management", "allow-remote"], kind: Kind::Bool },
];

pub const SECRET_V8: &[&str] = &["management", "secret-key"];
pub const SECRET_LEGACY: &[&str] = &["remote-management", "secret-key"];
pub const STRATEGIES: &[&str] = &["round-robin", "fill-first", "weighted-round-robin"];

/// Конфиг в раскладке v8 (`config-version: 8` или разделы v8 в корне).
pub fn is_v8(root: &Value) -> bool {
    get(root, &["config-version"]).and_then(Value::as_i64).is_some_and(|v| v >= 8)
        || ["server", "access", "observability", "oauth"].iter().any(|k| get(root, &[k]).is_some_and(Value::is_mapping))
}

/// Путь поля в этом файле: где оно уже есть, иначе по раскладке файла.
pub fn path_for<'a>(root: &Value, v8: &'a [&'a str], legacy: &'a [&'a str]) -> &'a [&'a str] {
    if get(root, v8).is_some() {
        v8
    } else if get(root, legacy).is_some() {
        legacy
    } else if is_v8(root) {
        v8
    } else {
        legacy
    }
}

/// Список клиентских ключей: `access.api-keys` (v8) или корневой `api-keys` старой раскладки.
pub fn client_keys_path(root: &Value) -> &'static [&'static str] {
    if get(root, &["access", "api-keys"]).is_some() {
        &["access", "api-keys"]
    } else if get(root, &["api-keys"]).is_some_and(Value::is_sequence) {
        &["api-keys"]
    } else if is_v8(root) {
        &["access", "api-keys"]
    } else {
        &["api-keys"]
    }
}

pub fn client_keys(root: &Value) -> Vec<String> {
    get(root, client_keys_path(root))
        .and_then(Value::as_sequence)
        .map(|s| s.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Значения полей формы (как JSON).
pub fn read_fields(root: &Value) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    for f in FIELDS {
        let v = get(root, path_for(root, f.v8, f.legacy));
        let j = match (f.kind, v) {
            (_, None) | (_, Some(Value::Null)) => serde_json::Value::Null,
            (Kind::Int, Some(v)) => v.as_i64().map(Into::into).unwrap_or(serde_json::Value::Null),
            (Kind::Bool, Some(v)) => v.as_bool().map(Into::into).unwrap_or(serde_json::Value::Null),
            (Kind::Str, Some(v)) => v.as_str().map(|s| s.to_string().into()).unwrap_or(serde_json::Value::Null),
        };
        out.insert(f.id.to_string(), j);
    }
    out
}

/// Применить поля формы к тексту конфига. Незнакомые поля — ошибка; `null` — не трогать.
pub fn apply_fields(text: &str, patch: &serde_json::Map<String, serde_json::Value>) -> anyhow::Result<String> {
    let root = parse(text)?;
    let mut doc = Doc::parse(text);
    for (id, val) in patch {
        let f = FIELDS.iter().find(|f| f.id == id).ok_or_else(|| anyhow!("Неизвестное поле {id}"))?;
        if val.is_null() {
            continue;
        }
        let rendered = match f.kind {
            Kind::Int => {
                let n = val.as_i64().or_else(|| val.as_str().and_then(|s| s.trim().parse().ok())).ok_or_else(|| anyhow!("{id}: нужно целое число"))?;
                if n < 0 {
                    bail!("{id}: не меньше нуля");
                }
                if id == "port" && !(1..=65535).contains(&n) {
                    bail!("Порт — от 1 до 65535");
                }
                n.to_string()
            }
            Kind::Bool => val.as_bool().ok_or_else(|| anyhow!("{id}: нужно да или нет"))?.to_string(),
            Kind::Str => {
                let s = val.as_str().ok_or_else(|| anyhow!("{id}: нужна строка"))?.trim();
                if s.contains('\n') {
                    bail!("{id}: одна строка");
                }
                if id == "routingStrategy" && !STRATEGIES.contains(&s) {
                    bail!("Стратегия — одна из: {}", STRATEGIES.join(", "));
                }
                if id == "proxyUrl" {
                    super::proxy::normalize(s)?;
                }
                if id == "authDir" && s.is_empty() {
                    bail!("Папка учёток не может быть пустой");
                }
                quote(s)
            }
        };
        doc.set_scalar(path_for(&root, f.v8, f.legacy), &rendered)?;
    }
    let out = doc.text();
    validate(&out)?;
    Ok(out)
}

/// Итоговый текст: YAML разбирается, порт в пределах.
pub fn validate(text: &str) -> anyhow::Result<()> {
    let root = parse(text)?;
    if !root.is_mapping() {
        bail!("config.yaml должен быть словарём");
    }
    let port = get(&root, path_for(&root, &["server", "port"], &["port"]));
    if let Some(p) = port {
        let n = p.as_i64().ok_or_else(|| anyhow!("Порт — не число"))?;
        if !(1..=65535).contains(&n) {
            bail!("Порт — от 1 до 65535");
        }
    }
    Ok(())
}

/// Задать ключ управления (открытым текстом: CLIProxy сам заменит его хэшем при запуске).
pub fn set_secret(text: &str, secret: &str) -> anyhow::Result<String> {
    let root = parse(text)?;
    let mut doc = Doc::parse(text);
    doc.set_scalar(path_for(&root, SECRET_V8, SECRET_LEGACY), &quote(secret))?;
    let out = doc.text();
    validate(&out)?;
    Ok(out)
}

/// Заменить клиентский ключ `old` на `new` в списке (нет `old` — дописать `new`).
pub fn replace_client_key(text: &str, old: Option<&str>, new: &str) -> anyhow::Result<String> {
    let root = parse(text)?;
    let path = client_keys_path(&root);
    let mut keys = client_keys(&root);
    match old.and_then(|o| keys.iter().position(|k| k == o)) {
        Some(i) => keys[i] = new.to_string(),
        None if !keys.iter().any(|k| k == new) => keys.push(new.to_string()),
        None => {}
    }
    let mut doc = Doc::parse(text);
    doc.set_list(path, &keys)?;
    let out = doc.text();
    validate(&out)?;
    if !client_keys(&parse(&out)?).iter().any(|k| k == new) {
        bail!("ключ не записался в список клиентских ключей");
    }
    Ok(out)
}

/// Конфиг для новой установки (раскладка v8).
pub fn fresh_config(port: u16, auth_dir: &str, client_key: &str, management_key: &str) -> String {
    format!(
        "# Создано S.L.V.S. (Настройки → CLIProxy). Полный список настроек — config.example.yaml из релиза.\n\
         config-version: 8\n\
         server:\n  host: \"127.0.0.1\"\n  port: {port}\n\
         management:\n  allow-remote: false\n  secret-key: {}\n\
         access:\n  api-keys:\n    - {}\n\
         oauth:\n  auth-dir: {}\n",
        quote(management_key),
        quote(client_key),
        quote(auth_dir)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY: &str = "# мой конфиг\nport: 8317 # порт\nhost: \"\"\nauth-dir: \"~/.cli-proxy-api\"\n\nremote-management:\n  allow-remote: false\n  secret-key: \"$2a$hash\"\n\napi-keys:\n  - \"old-key\" # клиент\n  - \"other\"\n\nopenai-compatibility:\n  - name: \"bothub\"\n    base-url: \"https://bothub.chat/api/v2/openai/v1\"\n    api-key-entries:\n      - api-key: \"sk-bothub\"\nunknown-key: 42\nrouting:\n  strategy: round-robin\n";

    #[test]
    fn legacy_round_trip_keeps_unknown_and_comments() {
        let mut patch = serde_json::Map::new();
        patch.insert("port".into(), 9000.into());
        patch.insert("debug".into(), true.into());
        patch.insert("routingStrategy".into(), "fill-first".into());
        patch.insert("requestRetry".into(), 5.into());
        patch.insert("host".into(), serde_json::Value::Null);
        let out = apply_fields(LEGACY, &patch).unwrap();
        assert!(out.contains("port: 9000 # порт"), "{out}");
        assert!(out.contains("# мой конфиг"));
        assert!(out.contains("unknown-key: 42"));
        assert!(out.contains("sk-bothub"));
        let root = parse(&out).unwrap();
        assert_eq!(get(&root, &["debug"]).unwrap().as_bool(), Some(true));
        assert_eq!(get(&root, &["request-retry"]).unwrap().as_i64(), Some(5));
        assert_eq!(get(&root, &["routing", "strategy"]).unwrap().as_str(), Some("fill-first"));
        assert_eq!(get(&root, &["openai-compatibility"]).unwrap().as_sequence().unwrap().len(), 1);
        // Не тронутое — побайтно на месте.
        let unchanged: Vec<&str> = LEGACY.lines().filter(|l| !l.starts_with("port") && !l.contains("strategy")).collect();
        for l in unchanged {
            assert!(out.contains(l), "пропала строка {l:?}");
        }
    }

    #[test]
    fn v8_paths_and_inserted_sections() {
        let v8 = "config-version: 8\nserver:\n  host: \"\"\n  port: 8317\n# комментарий\naccess:\n  api-keys:\n    - \"a\"\nfoo:\n  bar: 1\n";
        let mut patch = serde_json::Map::new();
        patch.insert("port".into(), 8400.into());
        patch.insert("loggingToFile".into(), true.into());
        patch.insert("proxyUrl".into(), "socks5://127.0.0.1:1080".into());
        let out = apply_fields(v8, &patch).unwrap();
        let root = parse(&out).unwrap();
        assert_eq!(get(&root, &["server", "port"]).unwrap().as_i64(), Some(8400));
        assert_eq!(get(&root, &["observability", "logs", "logging-to-file"]).unwrap().as_bool(), Some(true));
        assert_eq!(get(&root, &["requests", "proxy-url"]).unwrap().as_str(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(get(&root, &["foo", "bar"]).unwrap().as_i64(), Some(1));
        assert!(out.contains("# комментарий"));
        assert!(get(&root, &["port"]).is_none(), "не в старую раскладку");
    }

    #[test]
    fn rejects_bad_values() {
        let mut patch = serde_json::Map::new();
        patch.insert("port".into(), 70000.into());
        assert!(apply_fields(LEGACY, &patch).is_err());
        let mut patch = serde_json::Map::new();
        patch.insert("routingStrategy".into(), "random".into());
        assert!(apply_fields(LEGACY, &patch).is_err());
        assert!(apply_fields("a: [", &serde_json::Map::new()).is_err());
    }

    #[test]
    fn client_key_and_secret() {
        let out = replace_client_key(LEGACY, Some("old-key"), "new-key").unwrap();
        let root = parse(&out).unwrap();
        assert_eq!(client_keys(&root), vec!["new-key", "other"]);
        assert!(!out.contains("old-key"));
        assert!(out.contains("unknown-key: 42"));
        let out = replace_client_key(&out, None, "third").unwrap();
        assert_eq!(client_keys(&parse(&out).unwrap()), vec!["new-key", "other", "third"]);
        let out = set_secret(&out, "mgmt").unwrap();
        assert_eq!(get(&parse(&out).unwrap(), &["remote-management", "secret-key"]).unwrap().as_str(), Some("mgmt"));
        // Пустой конфиг: ключи появляются в старой раскладке.
        let out = replace_client_key("", None, "k").unwrap();
        assert_eq!(client_keys(&parse(&out).unwrap()), vec!["k"]);
        // v8 без списка: access.api-keys.
        let out = replace_client_key("config-version: 8\nserver:\n  port: 1\n", None, "k").unwrap();
        assert_eq!(get(&parse(&out).unwrap(), &["access", "api-keys"]).unwrap().as_sequence().unwrap().len(), 1);
        // Строчная запись списка переводится в блочную.
        let out = replace_client_key("api-keys: [\"a\", \"b\"]\nport: 1\n", Some("b"), "c").unwrap();
        assert_eq!(client_keys(&parse(&out).unwrap()), vec!["a", "c"]);
    }

    #[test]
    fn fresh_config_parses() {
        let t = fresh_config(8317, "~/.cli-proxy-api", "c", "m");
        let root = parse(&t).unwrap();
        assert!(is_v8(&root));
        assert_eq!(client_keys(&root), vec!["c"]);
        assert_eq!(read_fields(&root)["port"], 8317);
    }
}

#[cfg(test)]
mod crlf_tests {
    use super::*;

    /// Конфиг, сохранённый Блокнотом Windows: CRLF и BOM. Правка находит секции (`server:\r` —
    /// тоже ключ), не дублирует их и сохраняет переводы строк и BOM файла.
    #[test]
    fn windows_line_endings_and_bom_survive_edits() {
        let v8 = "\u{feff}# мой конфиг\r\nconfig-version: 8\r\nserver:\r\n  host: \"127.0.0.1\"\r\n  port: 8317\r\nmanagement:\r\n  allow-remote: false\r\n  secret-key: \"\"\r\naccess:\r\n  api-keys:\r\n    - \"old\"\r\n";
        let out = set_secret(v8, "mg-new").unwrap();
        assert_eq!(out.matches("management:").count(), 1, "{out:?}");
        assert!(out.starts_with('\u{feff}') && out.contains("  secret-key: \"mg-new\"\r\n"), "{out:?}");
        assert!(!out.replace("\r\n", "").contains('\n'), "все строки — CRLF: {out:?}");
        let mut patch = serde_json::Map::new();
        patch.insert("port".into(), 9000.into());
        let out = apply_fields(&out, &patch).unwrap();
        assert_eq!(out.matches("server:").count(), 1, "{out:?}");
        let root = parse(&out).unwrap();
        assert_eq!(get(&root, &["server", "port"]).and_then(|v| v.as_u64()), Some(9000));
        let out = replace_client_key(&out, Some("old"), "new-key").unwrap();
        assert_eq!(client_keys(&parse(&out).unwrap()), ["new-key"]);
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
    }
}
