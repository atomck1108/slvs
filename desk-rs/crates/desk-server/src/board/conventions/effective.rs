use super::*;

// ---------- действующие правила ----------

fn owner_conf(entry: &Value) -> &Value {
    &entry[LIVE_KEY]
}

/// Действующие правила репозитория `name` (папка `path`) по записи проекта.
pub fn effective(entry: &Value, name: &str, path: &Path) -> Rules {
    let found = discover(path, false);
    effective_with(entry, name, &found)
}

pub fn effective_with(entry: &Value, name: &str, found: &Discovered) -> Rules {
    let conf = owner_conf(entry);
    let own = &conf["repos"][name];
    let off = own["off"].as_bool().unwrap_or(false);
    let cur = &entry[STATE_KEY]["curator"][name];
    let proj = &conf["project"];
    let mut fields: BTreeMap<String, Eff> = BTreeMap::new();
    for k in FIELDS {
        let pick = if !empty(&own[k]) {
            Some((own[k].clone(), ORIGIN_OWNER, "настройки репозитория".to_string()))
        } else if !off && !empty(&cur[k]) {
            Some((cur[k].clone(), ORIGIN_CURATOR, cur["_source"].as_str().unwrap_or("куратор").to_string()))
        } else if let Some(s) = found.rules.get(k).filter(|_| !off) {
            Some((s.value.clone(), ORIGIN_FOUND, s.source.clone()))
        } else if !empty(&proj[k]) {
            Some((proj[k].clone(), ORIGIN_PROJECT, "настройки проекта".to_string()))
        } else {
            None
        };
        if let Some((value, origin, source)) = pick {
            fields.insert(k.into(), Eff { value, origin: origin.into(), source });
        }
    }
    let any = !fields.is_empty();
    derive(&mut fields);
    let mut r = Rules { repo: name.into(), fields, any, gate: false, gate_set: false };
    // Ворота: владелец у репозитория → владелец у проекта; не задано — включены, если есть что проверять.
    let explicit = own["gate"].as_bool().or(conf["gate"].as_bool());
    r.gate = explicit.unwrap_or(true) && r.checkable();
    r.gate_set = explicit.is_some();
    r
}

fn esc(s: &str) -> String {
    regex::escape(s)
}

/// Недостающее — из стиля: формат первой строки, пример, шаблоны панели.
fn derive(f: &mut BTreeMap<String, Eff>) {
    let get = |f: &BTreeMap<String, Eff>, k: &str| f.get(k).and_then(|e| e.value.as_str()).map(str::to_string).filter(|s| !s.trim().is_empty());
    let mut style = get(f, "commitStyle");
    if style.is_none() {
        // Стиль по своему формату: `^#\d+` — номер задачи, `feat|fix` — conventional.
        if let Some(p) = get(f, "commitPattern") {
            style = if p.starts_with("^\\[#") || p.starts_with("^\\[?#") {
                Some("issue-bracket".into())
            } else if p.starts_with("^#") || p.starts_with("^(#") {
                Some("issue".into())
            } else if p.contains("feat") && p.contains("fix") {
                Some("conventional".into())
            } else {
                None
            };
        }
    }
    let Some(style) = style else { return };
    let src = format!("стиль {style}");
    let add = |f: &mut BTreeMap<String, Eff>, k: &str, v: Value| {
        if !f.contains_key(k) && !empty(&v) {
            f.insert(k.into(), Eff { value: v, origin: ORIGIN_DERIVED.into(), source: src.clone() });
        }
    };
    let en = get(f, "language").as_deref() == Some("en");
    let types: Vec<String> = {
        let t = f.get("commitTypes").map(|e| list_of(&e.value)).unwrap_or_default();
        if t.is_empty() {
            CONVENTIONAL_TYPES.iter().map(|s| s.to_string()).collect()
        } else {
            t
        }
    };
    let (pattern, example, merge, sync) = match style.as_str() {
        "conventional" => (
            format!(r"^({})(\([^)]+\))?!?: \S", types.iter().map(|t| esc(t)).collect::<Vec<_>>().join("|")),
            if en { "feat: add export to CSV".to_string() } else { "feat: добавлен экспорт в CSV".to_string() },
            "{type}: {task.title}".to_string(),
            if en { "chore: merge {base}".to_string() } else { "chore: влита {base}".to_string() },
        ),
        "issue" => (r"^#\d+:?\s+\S".into(), if en { "#1234 Fix login form".into() } else { "#1234 Исправлена форма входа".into() }, "#{redmine} {task.title}".into(), if en { "#{redmine} Merge {base}".into() } else { "#{redmine} Влита {base}".into() }),
        "issue-bracket" => (r"^\[#\d+\]:?\s+\S".into(), if en { "[#1234] Fix login form".into() } else { "[#1234] Исправлена форма входа".into() }, "[#{redmine}] {task.title}".into(), if en { "[#{redmine}] Merge {base}".into() } else { "[#{redmine}] Влита {base}".into() }),
        "jira" => (r"^\[?[A-Z][A-Z0-9]+-\d+\]?:?\s+\S".into(), "ABC-123 Fix login form".into(), String::new(), String::new()),
        _ => return,
    };
    add(f, "commitPattern", json!(pattern));
    add(f, "commitExample", json!(example));
    add(f, "mergeTemplate", json!(merge));
    add(f, "syncTemplate", json!(sync));
    let title = f.get("mergeTemplate").map(|e| e.value.clone()).unwrap_or(Value::Null);
    add(f, "prTitleTemplate", title);
    if let Some(t) = get(f, "branchTemplate") {
        add(f, "branchPattern", json!(branch_regex(&t)));
    }
}

fn branch_regex(t: &str) -> String {
    let mut out = String::from("^");
    let ph = re(r"\{[^}]+\}");
    let mut last = 0;
    for m in ph.find_iter(t) {
        out.push_str(&esc(&t[last..m.start()]));
        out.push_str(match m.as_str() {
            "{redmine}" | "{task.number}" => r"\d+",
            "{task.id}" => "[A-Za-z0-9]+",
            _ => "[A-Za-z0-9._-]+",
        });
        last = m.end();
    }
    out.push_str(&esc(&t[last..]));
    out.push('$');
    out
}
