use super::*;

// ---------- поиск правил ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Area {
    Commit,
    Branch,
    Pr,
}

pub(super) fn re(p: &str) -> Regex {
    Regex::new(p).expect("regex")
}

fn pr_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"(?i)(\bpr\b|\bmr\b|pull[ -]?request|merge[ -]?request|пул+-?реквест|мерж-?реквест|\bмр\b)"))
}

fn area_of(line: &str) -> Option<Area> {
    let l = line.to_lowercase();
    if pr_re().is_match(&l) {
        return Some(Area::Pr);
    }
    let branch = l.contains("ветк") || l.contains("ветв") || l.contains("branch");
    let commit = l.contains("коммит") || l.contains("commit");
    match (commit, branch) {
        (true, _) => Some(Area::Commit),
        (false, true) => Some(Area::Branch),
        _ => None,
    }
}

/// Строки документа о коммитах, ветках и PR: (область, номер строки, текст), и код в этих разделах.
fn relevant_lines(text: &str, whole: Option<Area>) -> Vec<(Area, usize, String)> {
    let mut out = Vec::new();
    let mut section: Option<(Area, usize)> = None;
    let mut in_code = false;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if !in_code && line.starts_with('#') && line.chars().nth(line.chars().take_while(|c| *c == '#').count()) == Some(' ') {
            let level = line.chars().take_while(|c| *c == '#').count();
            match area_of(line) {
                Some(a) => section = Some((a, level)),
                None if section.is_some_and(|(_, l)| l >= level) => section = None,
                None => {}
            }
            continue;
        }
        if line.is_empty() || line == "---" {
            continue;
        }
        let area = if in_code { section.map(|s| s.0).or(whole) } else { area_of(line).or(section.map(|s| s.0)).or(whole) };
        if let Some(a) = area {
            out.push((a, i + 1, if in_code { format!("`{line}`") } else { line.to_string() }));
        }
    }
    out
}

fn code_spans(line: &str) -> Vec<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"`([^`]+)`")).captures_iter(line).map(|c| c[1].trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn conv_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"^([a-z]+)(\([^)]*\))?!?: \S"))
}

fn issue_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"^(\[?)#(\d+|<[^>]+>|\{[^}]+\}|N)(\]?):?\s+\S"))
}

fn jira_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"^\[?[A-Z][A-Z0-9]+-(\d+|<[^>]+>)\]?:?\s+\S"))
}

/// Стиль по примеру сообщения: `conventional` / `issue` / `issue-bracket` / `jira`.
fn style_of_example(s: &str) -> Option<&'static str> {
    if let Some(c) = issue_re().captures(s) {
        return Some(if &c[1] == "[" { "issue-bracket" } else { "issue" });
    }
    if jira_re().is_match(s) {
        return Some("jira");
    }
    if conv_re().captures(s).is_some_and(|c| CONVENTIONAL_TYPES.contains(&&c[1]) || c[1].len() <= 8) && !s.starts_with("http") && !s.contains("://") {
        return Some("conventional");
    }
    None
}

fn put(out: &mut Discovered, key: &str, value: Value, source: &str) {
    if empty(&value) || out.rules.contains_key(key) {
        return;
    }
    out.rules.insert(key.into(), Sourced { value, source: source.into() });
}

fn clean_note(line: &str) -> String {
    let l = line.trim_start_matches(['-', '*', '+', '>', ' ']).trim();
    let l = l.replace("**", "");
    if l.chars().count() > 220 {
        format!("{}…", l.chars().take(220).collect::<String>())
    } else {
        l
    }
}

pub(super) fn scan_repo(repo: &Path) -> Discovered {
    let mut out = Discovered::default();
    let mut notes: Vec<Sourced> = Vec::new();
    for f in rule_files(repo) {
        let Ok(text) = std::fs::read_to_string(repo.join(&f)) else { continue };
        out.files.push(f.clone());
        let lower = f.to_lowercase();
        if lower.contains("commitlint") || f == "package.json" {
            scan_commitlint(&text, &f, &mut out);
        } else if lower.contains("commit-msg") {
            scan_hook(&text, &f, &mut out);
        } else if lower.contains("pull_request_template") || lower.contains("merge_request_templates") {
            put(&mut out, "prBodyTemplate", json!(body_template(&text)), &f);
        } else {
            // Скилл, команда или правило Cursor о коммитах — целиком о коммитах.
            let whole = if f == ".gitmessage" {
                Some(Area::Commit)
            } else if f.starts_with(".claude/") || f.starts_with(".cursor/") {
                let (name, desc, _) = super::super::skill_inject::parse_skill(&text);
                let probe = format!("{f} {} {desc}", name.unwrap_or_default());
                is_rules_name(&probe).then(|| area_of(&probe).unwrap_or(Area::Commit))
            } else {
                None
            };
            scan_doc(&text, &f, whole, &mut out, &mut notes);
        }
    }
    if !notes.is_empty() {
        let list: Vec<String> = notes.iter().map(|n| n.value.as_str().unwrap_or("").to_string()).collect();
        let sources: Vec<String> = notes.iter().map(|n| n.source.clone()).fold(Vec::new(), |mut v, s| {
            let file = s.split(':').next().unwrap_or("").to_string();
            if !v.contains(&file) {
                v.push(file);
            }
            v
        });
        put(&mut out, "notes", json!(list), &sources.join(", "));
    }
    out
}

fn scan_commitlint(text: &str, f: &str, out: &mut Discovered) {
    if text.contains("config-conventional") || text.contains("conventional-changelog") {
        put(out, "commitStyle", json!("conventional"), f);
    }
    if let Some(c) = re(r#"header-max-length['"]?\s*:\s*\[\s*\d\s*,\s*['"]always['"]\s*,\s*(\d+)"#).captures(text) {
        put(out, "subjectMax", json!(c[1].parse::<u64>().unwrap_or(0)), f);
    }
    if let Some(c) = re(r#"type-enum['"]?\s*:\s*\[\s*\d\s*,\s*['"]always['"]\s*,\s*\[([^\]]*)\]"#).captures(text) {
        let types: Vec<String> = re(r#"['"]([a-z0-9-]+)['"]"#).captures_iter(&c[1]).map(|x| x[1].to_string()).collect();
        put(out, "commitTypes", json!(types), f);
    }
    if let Some(c) = re(r"headerPattern\s*:\s*/(.+?)/[a-z]*\s*[,}\n]").captures(text) {
        if Regex::new(&c[1]).is_ok() {
            put(out, "commitPattern", json!(c[1].to_string()), f);
        }
    }
    if text.contains("config-conventional") && !out.rules.contains_key("subjectMax") {
        // Умолчание @commitlint/config-conventional.
        put(out, "subjectMax", json!(100), &format!("{f} (config-conventional)"));
    }
}

fn scan_hook(text: &str, f: &str, out: &mut Discovered) {
    if let Some(c) = re(r#"grep\s+-[A-Za-z]*E[A-Za-z]*\s+['"]([^'"]+)['"]"#).captures(text) {
        if Regex::new(&c[1]).is_ok() {
            put(out, "commitPattern", json!(c[1].to_string()), f);
        }
    }
}

/// Шаблон PR/MR: описание задачи — после заголовка «Описание»/«Description», иначе в начале.
fn body_template(text: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let pos = lines.iter().position(|l| {
        let l = l.trim().to_lowercase();
        l.starts_with('#') && ["описан", "descri", "summary", "что сделано", "what"].iter().any(|w| l.contains(w))
    });
    match pos {
        Some(i) => {
            lines.insert(i + 1, "{task.description}".into());
            lines.join("\n")
        }
        None => format!("{{task.description}}\n\n{}", text.trim()),
    }
}

/// Шаблон ветки по примеру: `<номер>`/цифры — `{redmine}`, `<описание>`/слова — `{slug}`.
fn branch_template(example: &str) -> Option<String> {
    let ex = example.trim().trim_matches(['"', '\'', '«', '»']);
    let (prefix, rest) = ex.split_once('/')?;
    if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || matches!(prefix, "origin" | "refs" | "src" | "docs" | "http:" | "https:") {
        return None;
    }
    if rest.is_empty() || rest.contains('.') && !rest.contains('<') {
        return None;
    }
    let ph = re(r"<([^>]+)>|\{([^}]+)\}");
    let mut t = String::new();
    let mut last = 0;
    let mut placeholders = 0;
    for c in ph.captures_iter(rest) {
        let m = c.get(0).unwrap();
        t.push_str(&rest[last..m.start()]);
        let inner = c.get(1).or(c.get(2)).unwrap().as_str().to_lowercase();
        let issue = ["redmine", "issue", "номер", "задач", "id", "number", "ticket", "тикет", "#"].iter().any(|w| inner.contains(w));
        t.push_str(if issue { "{redmine}" } else { "{slug}" });
        last = m.end();
        placeholders += 1;
    }
    t.push_str(&rest[last..]);
    if placeholders == 0 {
        // Буквальный пример: `feature/1234-short-name`.
        let lit = re(r"^(\d+)([-_].+)?$");
        let c = lit.captures(&t)?;
        t = format!("{{redmine}}{}", if c.get(2).is_some() { "-{slug}" } else { "" });
    }
    Some(format!("{prefix}/{t}"))
}

fn scan_doc(text: &str, f: &str, whole: Option<Area>, out: &mut Discovered, notes: &mut Vec<Sourced>) {
    let lines = relevant_lines(text, whole);
    if lines.is_empty() {
        return;
    }
    let src = |n: usize| format!("{f}:{n}");
    let req_words = ["обязат", "required", "must", "добав", "заканчив", "end with", "trailer", "трейлер", "всегда", "always", "нужен", "нужна", "должн"];
    let trailer_re = re(r"\b([A-Z][a-z]+(?:-[A-Za-z]+)+):");
    let len_re = re(r"(?i)(\d{2,3})\s*(символ|знак|chars|characters|character|букв)");
    let issue_text = re(r"#(\d{2,}|<[^>]+>|N\b|номер)");
    let ru_re = re(r"(?i)(на|по-)\s*русск|in russian|russian");
    let en_re = re(r"(?i)(на|по-)\s*английск|in english|english");
    let path_re = re(r"\b[a-z][a-z0-9_-]*/[^\s`'\x22«»,;()]+");
    let closes_re = re(r"(?i)\b(closes|fixes|refs|resolves|close|fix|ref)\s+#(\d+|<[^>]+>|N\b)");
    for (area, n, line) in &lines {
        let lower = line.to_lowercase();
        let spans = code_spans(line);
        match area {
            Area::Commit => {
                for s in &spans {
                    if s.starts_with('^') && Regex::new(s).is_ok() {
                        put(out, "commitPattern", json!(s), &src(*n));
                    } else if let Some(st) = style_of_example(s) {
                        put(out, "commitStyle", json!(st), &src(*n));
                        if !s.contains('<') && !s.contains('{') {
                            put(out, "commitExample", json!(s), &src(*n));
                        }
                    }
                }
                if lower.contains("conventional commit") {
                    put(out, "commitStyle", json!("conventional"), &src(*n));
                }
                if issue_text.is_match(line) && ["redmine", "задач", "issue", "тикет", "ticket", "номер"].iter().any(|w| lower.contains(w)) {
                    let st = if line.contains("[#") { "issue-bracket" } else { "issue" };
                    put(out, "commitStyle", json!(st), &src(*n));
                }
                if ru_re.is_match(&lower) {
                    put(out, "language", json!("ru"), &src(*n));
                } else if en_re.is_match(&lower) {
                    put(out, "language", json!("en"), &src(*n));
                }
                if let Some(c) = len_re.captures(line) {
                    put(out, "subjectMax", json!(c[1].parse::<u64>().unwrap_or(0)), &src(*n));
                }
                if req_words.iter().any(|w| lower.contains(w)) {
                    let found: Vec<String> = trailer_re.captures_iter(line).map(|c| c[1].to_string()).collect();
                    if !found.is_empty() {
                        put(out, "trailers", json!(found), &src(*n));
                    }
                }
            }
            Area::Branch => {
                let found = path_re.find_iter(line).map(|m| m.as_str());
                if let Some(t) = spans.iter().map(String::as_str).chain(found).find_map(branch_template) {
                    put(out, "branchTemplate", json!(t), &src(*n));
                }
            }
            Area::Pr => {
                for s in &spans {
                    if let Some(st) = style_of_example(s) {
                        put(out, "prTitleTemplate", json!(title_template(st)), &src(*n));
                    }
                }
                if let Some(c) = closes_re.captures(line) {
                    put(out, "prBodyTemplate", json!(format!("{{task.description}}\n\n{} #{{redmine}}", &c[1])), &src(*n));
                }
            }
        }
        // Пункты правил — агенту и в карточку (кроме кода и строк из одного примера).
        let note = clean_note(line);
        if notes.len() < MAX_NOTES && note.chars().count() >= 12 && !line.starts_with('`') && !notes.iter().any(|x| x.value == json!(note)) {
            notes.push(Sourced { value: json!(note), source: src(*n) });
        }
    }
}

fn title_template(style: &str) -> String {
    match style {
        "conventional" => "{type}: {task.title}".into(),
        "issue" => "#{redmine} {task.title}".into(),
        "issue-bracket" => "[#{redmine}] {task.title}".into(),
        _ => "{task.title}".into(),
    }
}
