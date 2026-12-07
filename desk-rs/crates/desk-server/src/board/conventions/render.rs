use super::*;

// ---------- шаблоны ----------

/// Номер задачи Redmine: поле задачи или «#123 » в начале заголовка.
pub fn redmine_of(t: &Task) -> Option<i64> {
    static R: OnceLock<Regex> = OnceLock::new();
    t.redmine.or_else(|| R.get_or_init(|| re(r"^\[?#(\d+)\]?\s")).captures(t.title.trim()).and_then(|c| c[1].parse().ok()))
}

/// Заголовок без «#123 » в начале (номер подставит шаблон).
fn bare_title(t: &Task) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"^\[?#\d+\]?:?\s+")).replace(t.title.trim(), "").trim().to_string()
}

/// Подставить поля задачи; `None` — в шаблоне есть поле, которого у задачи нет (например, номера Redmine).
pub fn render(template: &str, t: &Task, base: &str) -> Option<String> {
    let redmine = redmine_of(t).map(|n| n.to_string()).unwrap_or_default();
    let kind = if super::super::skill_inject::is_bug_task(t) { "fix" } else { "feat" };
    let title = bare_title(t);
    let vals: [(&str, String); 9] = [
        ("{task.title}", title.clone()),
        ("{task.id}", t.id.clone()),
        ("{task.number}", if t.number > 0 { t.number.to_string() } else { String::new() }),
        ("{task.description}", t.description.trim().to_string()),
        ("{redmine}", redmine),
        ("{type}", kind.into()),
        ("{slug}", super::super::store::slug(&title)),
        ("{base}", base.to_string()),
        ("{branch}", t.branch.clone().unwrap_or_default()),
    ];
    let mut out = template.to_string();
    for (k, v) in &vals {
        if out.contains(k) {
            if v.is_empty() && *k != "{task.description}" {
                return None;
            }
            out = out.replace(k, v);
        }
    }
    Some(out)
}

pub(super) fn clip_subject(msg: String, max: Option<u64>) -> String {
    let Some(max) = max.map(|m| m as usize) else { return msg };
    let (first, rest) = msg.split_once('\n').map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((msg.clone(), None));
    let first = if first.chars().count() > max { format!("{}…", first.chars().take(max.saturating_sub(1)).collect::<String>().trim_end()) } else { first };
    match rest {
        Some(r) => format!("{first}\n{r}"),
        None => first,
    }
}

/// Имя трейлера из записи правила (`Refs: #{redmine}` → `Refs`).
pub(super) fn trailer_key(tr: &str) -> &str {
    tr.split(':').next().unwrap_or("").trim()
}

/// Требуемые трейлеры — в конец сообщения (значение — шаблон, если задан как `Refs: #{redmine}`).
pub(super) fn with_trailers(msg: String, r: &Rules, t: &Task) -> String {
    let trailers = r.list("trailers");
    if trailers.is_empty() {
        return msg;
    }
    let mut add = Vec::new();
    for tr in trailers {
        let key = trailer_key(&tr).to_string();
        let prefix = format!("{}:", key.to_lowercase());
        if key.is_empty() || msg.lines().any(|l| l.to_lowercase().starts_with(&prefix)) {
            continue;
        }
        let value = match tr.split_once(':').map(|x| x.1.trim()).filter(|v| !v.is_empty()) {
            Some(v) => render(v, t, "").unwrap_or_default(),
            None if key.eq_ignore_ascii_case("signed-off-by") => "S.L.V.S. <slvs@localhost>".into(),
            None if key.to_lowercase().starts_with("ref") => redmine_of(t).map(|n| format!("#{n}")).unwrap_or_default(),
            None => continue,
        };
        if !value.is_empty() {
            add.push(format!("{key}: {value}"));
        }
    }
    if add.is_empty() {
        msg
    } else {
        format!("{msg}\n\n{}", add.join("\n"))
    }
}

/// Сообщение по шаблону поля `key` или `fallback`, если правил нет или поле не подставить.
pub(super) fn message(r: &Rules, key: &str, t: &Task, base: &str, fallback: String) -> String {
    match r.str(key).and_then(|tpl| render(tpl, t, base)) {
        Some(m) => with_trailers(clip_subject(m, r.num("subjectMax")), r, t),
        None => fallback,
    }
}

// ---------- для панели ----------

pub(super) fn entry_of(desk: &Desk, pid: &str) -> Value {
    super::super::tuning::entry(desk, pid).unwrap_or(Value::Null)
}

/// (имя, папка) репозитория задачи: свой или по умолчанию у проекта.
pub fn task_repo(ctx: &ProjectCtx, t: &Task) -> Option<(String, PathBuf)> {
    match (&t.repo_name, &t.repo) {
        (Some(n), Some(p)) => Some((n.clone(), PathBuf::from(p))),
        (None, Some(p)) => ctx.repo(p).map(|(n, p)| (n.clone(), PathBuf::from(p))).or_else(|| Some((super::super::dir_name(p), PathBuf::from(p)))),
        _ => ctx.default_repo().map(|(n, p)| (n.clone(), PathBuf::from(p))),
    }
}

/// Действующие правила репозитория задачи.
pub fn for_task(desk: &Desk, ctx: &ProjectCtx, t: &Task) -> Option<Rules> {
    let (name, path) = task_repo(ctx, t)?;
    Some(effective(&entry_of(desk, &ctx.id), &name, &path))
}

/// Сообщение слияния ветки задачи в базу (`engine::finish`).
pub fn merge_message(desk: &Desk, ctx: &ProjectCtx, t: &Task) -> String {
    let fallback = format!("Задача {}: {}", t.id, t.title);
    let base = t.base_branch.clone().unwrap_or_default();
    match for_task(desk, ctx, t) {
        Some(r) => message(&r, "mergeTemplate", t, &base, fallback),
        None => fallback,
    }
}

/// Сообщение, с которым панель вливает базу в ветку задачи перед проверками (`quality::presync`).
pub fn sync_message(desk: &Desk, ctx: &ProjectCtx, t: &Task, base: &str) -> String {
    let fallback = format!("Влита {base} перед слиянием задачи");
    match for_task(desk, ctx, t) {
        Some(r) => message(&r, "syncTemplate", t, base, fallback),
        None => fallback,
    }
}

/// Свой коммит панели в репозитории (не задачи): у conventional — `chore: …`, иначе как есть.
pub fn panel_commit(desk: &Desk, pid: &str, repo: &Path, subject: &str) -> String {
    let name = super::super::project_ctx(&desk.config(), pid).and_then(|c| c.repos.iter().find(|(_, p)| Path::new(p) == repo).map(|(n, _)| n.clone())).unwrap_or_else(|| super::super::dir_name(&repo.to_string_lossy()));
    let r = effective(&entry_of(desk, pid), &name, repo);
    if r.str("commitStyle") == Some("conventional") && !subject.contains(':') {
        let mut c = subject.chars();
        let lowered = c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default();
        return format!("chore: {lowered}");
    }
    subject.to_string()
}

/// Имя ветки задачи по правилам репозитория; `None` — как раньше (`task/<id>-<slug>`).
pub fn branch_for(desk: &Desk, pid: &str, repo_name: &str, repo: &Path, t: &Task) -> Option<String> {
    let r = effective(&entry_of(desk, pid), repo_name, repo);
    let name = render(r.str("branchTemplate")?, t, "")?;
    let name: String = name.split_whitespace().collect::<Vec<_>>().join("-").chars().filter(|c| !matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')).collect();
    let name = name.trim_matches(['/', '.', '-']).replace("..", ".");
    (!name.is_empty()).then_some(name)
}

/// Заголовок и текст PR/MR (`engine::open_pr`).
pub fn pr_text(desk: &Desk, ctx: &ProjectCtx, t: &Task) -> (String, String) {
    let title = t.title.clone();
    let body = format!("{}\n\nЗадача доски S.L.V.S. {}.", t.description, t.id);
    let Some(r) = for_task(desk, ctx, t) else { return (title, body) };
    let base = t.base_branch.clone().unwrap_or_default();
    let title = match r.str("prTitleTemplate").and_then(|tpl| render(tpl, t, &base)) {
        Some(s) => clip_subject(s, r.num("subjectMax")),
        None => title,
    };
    let body = r.str("prBodyTemplate").and_then(|tpl| render(tpl, t, &base)).unwrap_or(body);
    (title, body)
}
