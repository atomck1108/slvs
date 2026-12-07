use super::*;

// ---------- проверка коммитов ----------

/// Замечания к одному сообщению коммита.
pub fn check_message(r: &Rules, msg: &str) -> Vec<String> {
    check_with(r, r.pattern().as_ref(), msg)
}

/// То же с готовым шаблоном первой строки (`r.pattern()`): не собирать regex на каждый коммит.
fn check_with(r: &Rules, pattern: Option<&Regex>, msg: &str) -> Vec<String> {
    let first = msg.lines().next().unwrap_or("").trim_end();
    let mut out = Vec::new();
    if let Some(p) = pattern {
        if !p.is_match(first) {
            out.push(format!("первая строка не по формату `{}`", p.as_str()));
        }
    }
    if let Some(max) = r.num("subjectMax") {
        let n = first.chars().count();
        if n as u64 > max {
            out.push(format!("первая строка {n} знаков, можно до {max}"));
        }
    }
    for tr in r.list("trailers") {
        let name = trailer_key(&tr);
        let prefix = format!("{}:", name.to_lowercase());
        if !name.is_empty() && !msg.lines().any(|l| l.trim().to_lowercase().starts_with(&prefix)) {
            out.push(format!("нет строки «{name}: …» в конце"));
        }
    }
    out
}

/// Коммит с замечаниями: (короткий sha, первая строка, замечания).
pub type Bad = (String, String, Vec<String>);

/// Свои коммиты ветки задачи (`base..HEAD`, без слияний) не по правилам.
pub async fn bad_commits(r: &Rules, wt: &Path, base: &str) -> Vec<Bad> {
    let Ok(log) = gitops::git(wt, &["log", "--no-merges", "--format=%h%x1f%B%x1e", &format!("{base}..HEAD")]).await else { return vec![] };
    let pattern = r.pattern();
    log.split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let (sha, msg) = rec.split_once('\u{1f}')?;
            let msg = msg.trim();
            let problems = check_with(r, pattern.as_ref(), msg);
            (!problems.is_empty()).then(|| (sha.trim().to_string(), msg.lines().next().unwrap_or("").to_string(), problems))
        })
        .collect()
}

/// Короткие правила и пример для агента и для сообщения возврата.
pub fn rules_text(r: &Rules, t: &Task) -> String {
    let mut lines = Vec::new();
    if let Some(p) = r.str("commitPattern") {
        lines.push(format!("- первая строка коммита — по формату `{p}`"));
    }
    if let Some(n) = r.num("subjectMax") {
        lines.push(format!("- первая строка не длиннее {n} знаков"));
    }
    match r.str("language") {
        Some("ru") => lines.push("- язык сообщений: русский".into()),
        Some("en") => lines.push("- язык сообщений: английский".into()),
        Some(l) => lines.push(format!("- язык сообщений: {l}")),
        None => {}
    }
    let trailers = r.list("trailers");
    if !trailers.is_empty() {
        lines.push(format!("- в конце сообщения строки: {}", trailers.join(", ")));
    }
    if r.fields.contains_key("branchTemplate") {
        if let Some(b) = &t.branch {
            lines.push(format!("- ветка задачи уже названа по правилам: {b} (не переименовывай)"));
        }
    }
    if let Some(p) = r.str("prTitleTemplate").and_then(|tpl| render(tpl, t, "")) {
        lines.push(format!("- заголовок PR/MR: «{p}» (PR открывает панель)"));
    }
    for n in r.list("notes").into_iter().take(6) {
        lines.push(format!("- {n}"));
    }
    let example = example_for(r, t);
    let mut s = lines.join("\n");
    if let Some(e) = example {
        s = format!("{s}\nПример верного сообщения: `{e}`");
    }
    if r.str("mergeTemplate").is_some_and(|m| m.contains("{redmine}")) {
        s = match redmine_of(t) {
            Some(n) => format!("{s}\nНомер задачи Redmine: #{n}."),
            None => format!("{s}\nУ задачи нет номера Redmine — спроси куратора (`ask_curator`), какой ставить."),
        };
    }
    s
}

/// Пример под эту задачу (шаблон слияния с её полями), если он проходит проверку; иначе — из правил.
fn example_for(r: &Rules, t: &Task) -> Option<String> {
    if let Some(m) = r.str("mergeTemplate").and_then(|tpl| render(tpl, t, "")) {
        let m = with_trailers(clip_subject(m, r.num("subjectMax")), r, t);
        if check_message(r, &m).is_empty() {
            return Some(m.replace('\n', " ⏎ "));
        }
    }
    r.str("commitExample").map(String::from)
}

/// Блок «Правила коммитов этого проекта» в сообщение фаз Running и Review — всем моделям.
pub fn phase_note(desk: &Desk, ctx: &ProjectCtx, task_id: &str, phase: &str) -> Option<String> {
    if !matches!(phase, "running" | "review") {
        return None;
    }
    let t = desk.board.task(&ctx.id, task_id).ok()?;
    let r = for_task(desk, ctx, &t)?;
    note_for(&r, &t, phase)
}

pub fn note_for(r: &Rules, t: &Task, phase: &str) -> Option<String> {
    if !r.any {
        return None;
    }
    let body = rules_text(r, t);
    if body.trim().is_empty() {
        return None;
    }
    let check = if r.gate { " Перед слиянием панель проверит каждый твой коммит в ветке задачи." } else { "" };
    let tail = if phase == "review" { "\nНа ревью сверь сообщения своих коммитов (`git log --no-merges <база>..HEAD`)." } else { "" };
    Some(format!("Правила коммитов этого проекта (репозиторий {}):{check}\n{body}{tail}", r.repo))
}

/// Ветка задачи уже опубликована (PR открыт) или у проекта git `ask`: историю не переписывать.
pub fn published(ctx: &ProjectCtx, t: &Task) -> bool {
    ctx.git == GitPolicy::Ask || t.pr_url.is_some()
}

fn list_bad(bad: &[Bad]) -> String {
    bad.iter().take(20).map(|(sha, first, p)| format!("- {sha} «{}»: {}", super::super::store::clip(first, 120), p.join("; "))).collect::<Vec<_>>().join("\n")
}

/// Отпечаток набора плохих коммитов (повторно об одном и том же не возвращать).
fn bad_sig(bad: &[Bad]) -> String {
    let mut s: Vec<&str> = bad.iter().map(|b| b.0.as_str()).collect();
    s.sort();
    format!("[коммиты {}]", s.join(","))
}

/// Текст возврата агенту. `published` — без переписывания истории.
pub fn return_text(r: &Rules, t: &Task, bad: &[Bad], base_sha: &str, published: bool) -> String {
    let head = format!("Коммиты ветки задачи не по правилам репозитория {}:\n{}\n\nПравила:\n{}", r.repo, list_bad(bad), rules_text(r, t));
    if published {
        format!("{head}\n\nВетка может быть уже опубликована (git проекта — ask или открыт PR): историю НЕ переписывай (без amend, reset и force-push). Следующие коммиты делай по правилам; что делать со старыми, решат куратор или владелец.")
    } else {
        format!(
            "{head}\n\nИсправь сообщения в своей ветке задачи (она не опубликована, менять можно только её): последний коммит — `git commit --amend -m \"…\"`; несколько — собери в один: `git reset --soft {base_sha} && git commit -m \"…\"`. Без `git rebase -i` и без push. Потом прогони проверки и снова доведи задачу до Review."
        )
    }
}

/// Шаг ворот «коммиты по правилам»: `Some((причина, сообщение агенту))` — вернуть задачу.
/// Об опубликованной ветке возвращается один раз на один набор коммитов, дальше не держит.
pub async fn gate_check(desk: &Desk, ctx: &ProjectCtx, t: &Task, wt: &Path, base: &str) -> Option<(String, String)> {
    let r = for_task(desk, ctx, t)?;
    if !r.gate {
        return None;
    }
    let bad = bad_commits(&r, wt, base).await;
    if bad.is_empty() {
        desk.board.log(&ctx.id, &t.id, "conventions", "коммиты по правилам");
        return None;
    }
    let published = published(ctx, t);
    let sig = bad_sig(&bad);
    if published && t.history.iter().any(|h| h.kind == "conventions" && h.text.contains(&sig)) {
        desk.board.log(&ctx.id, &t.id, "conventions", &format!("коммиты не по правилам, ветка опубликована — уже сообщено, не держу {sig}"));
        return None;
    }
    desk.board.log(&ctx.id, &t.id, "conventions", &format!("{} коммит(ов) не по правилам {sig}\n{}", bad.len(), list_bad(&bad)));
    let base_sha = gitops::git(wt, &["merge-base", base, "HEAD"]).await.map(|s| s.trim().chars().take(12).collect::<String>()).unwrap_or_else(|_| base.to_string());
    Some((format!("коммиты не по правилам: {}", bad.len()), return_text(&r, t, &bad, &base_sha, published)))
}

/// Ворота включены у репозитория задачи (для решения, прогонять ли ворота вообще).
pub fn gate_on(desk: &Desk, ctx: &ProjectCtx, t: &Task) -> bool {
    for_task(desk, ctx, t).is_some_and(|r| r.gate)
}

/// git `ask`: панель не вливает, но после «ИТОГ: готово» проверяет коммиты и, если что-то не по
/// правилам, возвращает задачу с одним сообщением (без переписывания истории) и пишет куратору.
pub async fn on_review_ask(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, report: &str) {
    if ctx.git != GitPolicy::Ask {
        return;
    }
    let Ok(t) = desk.board.task(&ctx.id, id) else { return };
    if t.status != "review" || t.frozen || t.phase_status.as_deref() != Some("ready") || t.pending_phase.is_some() {
        return;
    }
    if !matches!(super::super::prompts::review_verdict(report), Some(Ok(()))) {
        return;
    }
    let (Some(wt), Some(base)) = (t.worktree.clone(), t.base_branch.clone()) else { return };
    let Some((why, extra)) = gate_check(desk, ctx, &t, Path::new(&wt), &base).await else { return };
    super::super::session::curator_note(desk, &ctx.id, id, &format!("{why} — git ask: историю не переписываю, задача вернулась агенту с замечанием; решать тебе или владельцу"), true).await;
    if let Err(e) = super::super::engine::back_to(desk, ctx, id, "running", &extra).await {
        desk.board.log(&ctx.id, id, "conventions", &format!("не вернулась в работу: {e:#}"));
    }
}
