//! Инструменты MCP памяти: `plan_*`, `get_state`, `update_state`, `read_history`.

use super::*;

// ---------- инструменты MCP ----------

fn steps_arg(v: Option<&Value>) -> Vec<Step> {
    let Some(Value::Array(a)) = v else { return vec![] };
    a.iter()
        .filter_map(|x| match x {
            Value::String(s) => Some(Step { text: s.trim().to_string(), status: "todo".into(), ..Step::default() }),
            Value::Object(o) => Some(Step {
                text: o.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string(),
                status: o.get("status").and_then(Value::as_str).and_then(norm_status).unwrap_or("todo").to_string(),
                why: o.get("why").and_then(Value::as_str).map(String::from).filter(|s| !s.trim().is_empty()),
                note: o.get("note").and_then(Value::as_str).map(String::from).filter(|s| !s.trim().is_empty()),
                ext: crate::ext::step_ext(o),
                ..Step::default()
            }),
            _ => None,
        })
        .filter(|s| !s.text.is_empty())
        .collect()
}

fn str_arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn id_arg(a: &Value, k: &str) -> Option<u32> {
    match a.get(k)? {
        Value::Number(n) => n.as_u64().map(|n| n as u32),
        Value::String(s) => s.trim().trim_start_matches(['[', '#']).trim_end_matches(']').parse().ok(),
        _ => None,
    }
}

/// Ответ инструментов плана агенту: без архива «Сделано» (до `DONE_KEEP` пунктов) — он есть у
/// владельца в панели, а в каждом ответе только раздувал бы контекст; от него — число и последний.
fn plan_json(plan: &Plan, agent: &Agent) -> Value {
    let mut p = serde_json::to_value(plan).unwrap_or_default();
    if let Some(o) = p.as_object_mut() {
        o.remove("archive");
    }
    let done = plan.done();
    json!({ "plan": p, "line": plan.line(), "cap": agent.cap(), "active": plan.active().len(), "done": done.len(), "lastDone": done.last().map(|s| s.text.clone()) })
}

fn check_cap(plan: &Plan, agent: &Agent) -> anyhow::Result<()> {
    let n = plan.active().len();
    if n > agent.cap() {
        bail!(
            "The plan has {n} active items (limit {}): merge similar ones into one item (plan_update) or close extra ones (plan_step done|dropped). Small steps go to TodoWrite.",
            agent.cap()
        );
    }
    Ok(())
}

/// Один «сейчас»: новый текущий пункт снимает отметку с прежнего (он — дальше).
pub(super) fn single_doing(plan: &mut Plan, id: u32) {
    for s in plan.steps.iter_mut().filter(|s| s.id != id && s.status == "doing") {
        s.status = "todo".into();
    }
}

pub const TOOL_NAMES: [&str; 8] = ["plan_get", "plan_set", "plan_update", "plan_step", "plan_insert", "get_state", "update_state", "read_history"];

/// Предел ответа `read_history` (байт): по умолчанию и наибольший.
pub const READ_HISTORY_DEFAULT: usize = 8000;
pub const READ_HISTORY_MAX: usize = 20_000;

pub fn tools() -> Vec<Value> {
    let t = |name: &str, d: &str, props: Value, req: &[&str]| json!({ "name": name, "description": d, "inputSchema": { "type": "object", "properties": props, "required": req } });
    let s = |d: &str| json!({ "type": "string", "description": d });
    let id = || json!({ "type": "integer", "description": "plan item number ([3] in the plan block)" });
    let ci_run = || {
        s("the item waits for this GitHub Actions run: run URL (https://github.com/owner/repo/actions/runs/123), owner/repo#123 or the run id (project repository); implies status waiting; \"\" stops watching")
    };
    let mut list = vec![
        t("plan_get", "Your plan (work directions with statuses) and the current item.", json!({}), &[]),
        t(
            "plan_set",
            "Rewrite the plan: goal — what for, steps — task- or milestone-level work directions (strings or {text, status: doing|todo|paused|done, why}). No commands or small steps (those go to TodoWrite). Curator — up to 7 active, task agent — up to 5.",
            json!({ "goal": s("the goal of the plan"), "steps": { "type": "array", "items": {}, "description": "items in order" }, "reason": s("why the plan changes (for the owner)"),
                "touches": { "type": "array", "items": { "type": "string" }, "description": "task agent: files and globs the task will change (the queue does not run tasks with shared files in parallel)" } }),
            &["steps"],
        ),
        t(
            "plan_update",
            "Edit an item in place: text (e.g. «Выполнить последовательно задачи #1 ✓ #2 ● #3 ○»), status, note, why. Editing an item does not count as a new item. A question to the owner about an item: status waiting, waiting_for owner, question — the item waits, the others go on. Waiting for an external CI run: ci_run — the panel watches it (survives restarts), posts «[доска] CI <name> #<id>: <conclusion>, <url>» when it ends and wakes you; do not keep your own `gh run watch` loop.",
            json!({ "id": id(), "text": s("new item text"), "status": s("doing | todo | waiting | paused | done | dropped"), "note": s("briefly, where you are in this item"), "why": s("why the item"),
                "waiting_for": s("with waiting: owner, or #N / agent"), "question": s("with waiting_for owner: the question to the owner about this item — the other items go on"), "ci_run": ci_run() }),
            &["id"],
        ),
        t(
            "plan_step",
            "Mark an item: status doing (now) | done | waiting (waits for the owner or an agent) | paused | dropped | todo, note — brief. Waiting for an external CI run: status waiting with ci_run — the panel watches the run and posts the result as a [доска] note.",
            json!({ "id": id(), "status": s("doing | done | waiting (note says what for) | paused | dropped | todo"), "note": s("note"), "ci_run": ci_run() }),
            &["id", "status"],
        ),
        t(
            "plan_insert",
            "Add a direction to the plan. after: item id, \"current\" (default — after the current one), \"start\" or \"end\"; urgent: true — the owner said «срочно/сейчас»: the item becomes current, the previous one is paused.",
            json!({ "text": s("a work direction, not a command"), "after": s("id | current | start | end"), "why": s("why"), "urgent": { "type": "boolean" }, "reason": s("where the item comes from (owner's request, task result…)") }),
            &["text"],
        ),
        t(
            "get_state",
            "Your notes (owner's goal, decisions, what we wait for, next step, facts and paths, board journal) and the plan. section: \"archive\" — what compaction removed from the notes and the notes of a task that went to Done.",
            json!({ "section": s("archive (optional)") }),
            &[],
        ),
        t(
            "update_state",
            &format!("Update a notes section: section — goal | decisions | waiting | next | facts (or the heading), content — section text in English; mode: replace (default) or append.{}", crate::ext::NOTES_HINT),
            json!({ "section": s(&format!("goal | decisions | waiting | next | facts{}", crate::ext::NOTES.map(|(k, _)| format!(" | {k} (curator)")).unwrap_or_default())), "content": s("text"), "mode": s("replace | append") }),
            &["section", "content"],
        ),
        t(
            "read_history",
            "Read the earlier conversation that the handoff summarized (the part left out of «Последние ходы разговора»): turns by number (from, to) or by text search (query). Turn numbers match the summary. max_chars limits the reply (default 8000, max 20000); nextFrom — where to continue. part — id of another earlier conversation from `parts`.",
            json!({ "from": { "type": "integer", "description": "first turn number (from 1)" }, "to": { "type": "integer", "description": "last turn number" }, "query": s("text to search for (case-insensitive)"),
                "max_chars": { "type": "integer", "description": "reply size limit, bytes" }, "part": s("conversation id (default — the one before the handoff)") }),
            &[],
        ),
    ];
    crate::ext::memory_tools(&mut list);
    list
}

/// Вызов инструмента плана или записей; `None` — инструмент не отсюда.
pub async fn tool_call(desk: &Arc<Desk>, caller: &super::super::Caller, name: &str, a: &Value) -> Option<anyhow::Result<Value>> {
    if !TOOL_NAMES.contains(&name) {
        return None;
    }
    let pid = caller.project.as_str();
    let agent = match &caller.role {
        super::super::Role::Curator => Agent::Curator,
        super::super::Role::Task(t) => Agent::Task(t.clone()),
        super::super::Role::Chat => match &caller.chat {
            Some(k) => Agent::Chat(k.clone()),
            None => return Some(Err(anyhow::anyhow!("Tool {name} is not available to this session"))),
        },
    };
    let by = match agent {
        Agent::Curator => "curator",
        Agent::Task(_) => "agent",
        Agent::Chat(_) => "chat",
    };
    Some(run_tool(desk, pid, &agent, by, name, a).await)
}

async fn run_tool(desk: &Arc<Desk>, pid: &str, agent: &Agent, by: &str, name: &str, a: &Value) -> anyhow::Result<Value> {
    let store = &desk.board.memory;
    let notes: Vec<String> = match name {
        "plan_get" => return Ok(plan_json(&store.get(pid, agent).plan, agent)),
        "read_history" => return read_history(desk, pid, agent, a).await,
        "get_state" => {
            if str_arg(a, "section").is_some_and(|s| s.trim().eq_ignore_ascii_case("archive")) {
                return Ok(json!({ "archive": store.archive(pid, agent) }));
            }
            let m = store.get(pid, agent);
            return Ok(json!({ "state": store.state(pid, agent), "updatedAt": m.state_updated_at, "updatedBy": m.state_updated_by, "plan": plan_json(&m.plan, agent) }));
        }
        "update_state" => {
            let section = str_arg(a, "section").ok_or_else(|| anyhow!("Parameter section is required"))?;
            let content = a.get("content").and_then(Value::as_str).unwrap_or("");
            let append = str_arg(a, "mode") == Some("append");
            // Факты о хозяине (только у куратора): отдельный список по строке, без среза хвоста.
            if let Some((_, title)) = crate::ext::NOTES.filter(|_| *agent == Agent::Curator && crate::ext::is_notes(section)) {
                let mut err = None;
                store.edit_state(pid, agent, Some(by), |secs| {
                    let old = secs.iter().find(|(h, _)| h.eq_ignore_ascii_case(title)).map(|(_, b)| b.clone()).unwrap_or_default();
                    match crate::ext::notes_merged(&old, content, append) {
                        Ok(body) => {
                            secs.retain(|(h, _)| !h.eq_ignore_ascii_case(title));
                            if !body.is_empty() {
                                secs.push((title.to_string(), body));
                            }
                        }
                        Err(e) => err = Some(e),
                    }
                })?;
                if let Some(e) = err {
                    bail!(e);
                }
                touched(desk, pid, agent);
                crate::ext::notes_changed(desk);
                return Ok(json!({ "ok": true, "section": title }));
            }
            let title = section_title(section).ok_or_else(|| anyhow!("No section «{section}»: goal, decisions, waiting, next, facts{}", match crate::ext::NOTES {
                Some((key, _)) if *agent == Agent::Curator => format!(", {key}"),
                _ => String::new(),
            }))?;
            if title == JOURNAL {
                bail!("The board journal is kept by the panel");
            }
            let cut = store.edit_state(pid, agent, Some(by), |secs| set_section(secs, title, content, append))?;
            store.add_archive(pid, agent, "раздел сверх предела", &cut)?;
            touched(desk, pid, agent);
            maybe_compact(desk, pid, agent, "записки сверх бюджета");
            super::super::session::changed(desk, pid);
            return Ok(json!({ "ok": true, "section": title }));
        }
        "plan_set" => {
            let steps = steps_arg(a.get("steps"));
            let bad: Vec<String> = steps.iter().filter(|s| s.active()).filter_map(|s| trivial(&s.text).map(|w| format!("«{}» ({w})", store::clip(&s.text, 80)))).collect();
            if !bad.is_empty() {
                bail!("These are steps, not directions: {}. The plan holds task- or milestone-level directions («Довести PR #350 до слияния»); small steps go to TodoWrite. Merge them.", bad.join(", "));
            }
            let goal = str_arg(a, "goal").map(String::from);
            let reason = str_arg(a, "reason").map(|r| format!(" ({})", store::clip(r, 160))).unwrap_or_default();
            store.update(pid, agent, |m| -> anyhow::Result<Vec<String>> {
                let mut p = m.plan.clone();
                let old_active: Vec<String> = p.active().iter().map(|s| s.text.clone()).collect();
                // Сделанные — в архив; активные заменяются новыми.
                p.archive_done();
                p.steps.clear();
                if let Some(g) = goal.clone() {
                    p.goal = g;
                }
                for mut s in steps.clone() {
                    s.id = p.fresh_id();
                    if s.status == "done" {
                        s.done_at = Some(store::now());
                    }
                    p.steps.push(s);
                }
                if !p.steps.iter().any(|s| s.status == "doing") {
                    if let Some(s) = p.steps.iter_mut().find(|s| s.status == "todo") {
                        s.status = "doing".into();
                    }
                }
                if let Some(d) = p.steps.iter().find(|s| s.status == "doing").map(|s| s.id) {
                    single_doing(&mut p, d);
                }
                p.archive_done();
                check_cap(&p, agent)?;
                let dropped: Vec<String> = old_active.into_iter().filter(|t| !p.steps.iter().any(|s| &s.text == t)).collect();
                p.updated_at = Some(store::now());
                p.updated_by = Some(by.into());
                m.plan = p;
                let mut n = vec![format!("план записан заново{reason}")];
                if !dropped.is_empty() {
                    n.push(format!("снято: {}", dropped.iter().map(|d| format!("«{}»", store::clip(d, 60))).collect::<Vec<_>>().join(", ")));
                }
                Ok(n)
            })?
        }
        "plan_update" | "plan_step" => {
            let id = id_arg(a, "id").ok_or_else(|| anyhow!("Parameter id (item number) is required"))?;
            // `Some(None)` — перестать следить за запуском CI.
            let ci: Option<Option<CiRun>> = match a.get("ci_run") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = match v {
                        Value::String(s) => s.trim().to_string(),
                        Value::Number(n) => n.to_string(),
                        _ => bail!("ci_run: a run URL, owner/repo#id or the run id"),
                    };
                    if raw.is_empty() {
                        Some(None)
                    } else {
                        let repo = desk.config().project(pid).and_then(|p| p.github.clone());
                        Some(Some(CiRun::parse(&raw, repo.as_deref())?))
                    }
                }
            };
            let status = match str_arg(a, "status") {
                Some(s) => Some(norm_status(s).ok_or_else(|| anyhow!("status: doing, todo, waiting, paused, done or dropped"))?),
                None if name == "plan_step" => bail!("Parameter status is required"),
                None if matches!(ci, Some(Some(_))) => Some("waiting"),
                None => None,
            };
            if matches!(ci, Some(Some(_))) && status != Some("waiting") {
                bail!("ci_run goes with status waiting: the item waits for the run");
            }
            let text = str_arg(a, "text").map(String::from);
            if let Some(t) = &text {
                reject_trivial(t)?;
            }
            let note = a.get("note").and_then(Value::as_str).map(|s| s.trim().to_string());
            let why = str_arg(a, "why").map(String::from);
            let waiting_for = str_arg(a, "waiting_for").map(String::from);
            let question = str_arg(a, "question").map(String::from);
            let ext = a.as_object().map(crate::ext::step_ext).unwrap_or_default();
            store.update(pid, agent, |m| -> anyhow::Result<Vec<String>> {
                let mut p = m.plan.clone();
                if !p.steps.iter().any(|s| s.id == id) {
                    if let Some(i) = p.archive.iter().position(|s| s.id == id) {
                        // Сделанный пункт вернули в работу — обратно в план.
                        if status.is_some_and(|st| st != "done") {
                            let s = p.archive.remove(i);
                            p.steps.push(s);
                        } else {
                            bail!("Item [{id}] is already done and moved to «Сделано»");
                        }
                    }
                }
                let s = p.steps.iter_mut().find(|s| s.id == id).ok_or_else(|| anyhow!("No item [{id}] in the plan"))?;
                let mut what = Vec::new();
                if let Some(t) = text.clone().filter(|t| *t != s.text) {
                    s.text = t;
                    what.push(format!("пункт {id} обновлён: {}", store::clip(&s.text, 120)));
                }
                if let Some(st) = status.filter(|st| *st != s.status) {
                    s.status = st.into();
                    if st == "done" {
                        s.done_at = Some(store::now());
                    }
                    what.push(format!("пункт {id} {} {}", mark(st), match st {
                        "done" => "сделан",
                        "doing" => "— сейчас",
                        "paused" => "отложен",
                        "waiting" => "ждёт",
                        "dropped" => "снят",
                        _ => "— дальше",
                    }));
                }
                if let Some(n) = note.clone() {
                    s.note = (!n.is_empty()).then_some(n);
                }
                if let Some(w) = why.clone() {
                    s.why = Some(w);
                }
                crate::ext::merge_step(&mut s.ext, &ext);
                // Куратор взялся за пункт (обновил его) — ответ владельца учтён.
                if text.is_some() || status.is_some_and(|st| st != "waiting") {
                    s.answer = None;
                }
                if s.status == "waiting" {
                    match &ci {
                        Some(Some(run)) => {
                            if s.ci.as_ref().is_none_or(|c| c.repo != run.repo || c.id != run.id || !c.watched()) {
                                what.push(format!("пункт {id} ждёт CI {}#{}", run.repo, run.id));
                            }
                            s.ci = Some(run.clone());
                            s.waiting_for = Some("ci".into());
                        }
                        Some(None) => {
                            s.ci = None;
                            if s.waiting_for.as_deref() == Some("ci") {
                                s.waiting_for = None;
                            }
                        }
                        None => {}
                    }
                    if waiting_for.is_some() {
                        s.waiting_for = waiting_for.clone();
                    }
                    if question.is_some() {
                        s.question = question.clone();
                        what.push(format!("вопрос владельцу по пункту {id}: {}", store::clip(question.as_deref().unwrap_or(""), 120)));
                    }
                    if s.waiting_for.is_none() {
                        s.waiting_for = Some("owner".into());
                    }
                } else {
                    s.waiting_for = None;
                    s.question = None;
                    s.ci = None;
                }
                if status == Some("doing") {
                    single_doing(&mut p, id);
                }
                // Текущий сделан — следующим становится первый «дальше».
                if status == Some("done") && !p.steps.iter().any(|s| s.status == "doing") {
                    if let Some(n) = p.steps.iter_mut().find(|s| s.status == "todo") {
                        n.status = "doing".into();
                    }
                }
                p.archive_done();
                check_cap(&p, agent)?;
                p.updated_at = Some(store::now());
                p.updated_by = Some(by.into());
                m.plan = p;
                Ok(what)
            })?
        }
        "plan_insert" => {
            let text = str_arg(a, "text").ok_or_else(|| anyhow!("Parameter text is required"))?.to_string();
            reject_trivial(&text)?;
            let urgent = a.get("urgent").and_then(Value::as_bool).unwrap_or(false);
            let after = a.get("after").map(|v| match v {
                Value::String(s) => s.trim().to_string(),
                v => v.to_string(),
            });
            let why = str_arg(a, "why").map(String::from);
            let ext = a.as_object().map(crate::ext::step_ext).unwrap_or_default();
            let reason = str_arg(a, "reason").map(|r| format!(" ({})", store::clip(r, 120))).unwrap_or_default();
            store.update(pid, agent, |m| -> anyhow::Result<Vec<String>> {
                let mut p = m.plan.clone();
                let cur = p.current().map(|s| s.id);
                let pos = |p: &Plan, id: u32| p.steps.iter().position(|s| s.id == id);
                let at = if urgent {
                    cur.and_then(|c| pos(&p, c)).unwrap_or(p.steps.len())
                } else {
                    match after.as_deref() {
                        Some("start") => p.steps.iter().position(|s| s.active()).unwrap_or(p.steps.len()),
                        Some("end") => p.steps.len(),
                        None | Some("current") | Some("") => cur.and_then(|c| pos(&p, c)).map(|i| i + 1).unwrap_or(p.steps.len()),
                        Some(x) => {
                            let id: u32 = x.trim_start_matches(['[', '#']).trim_end_matches(']').parse().map_err(|_| anyhow!("after: item id, current, start or end"))?;
                            pos(&p, id).map(|i| i + 1).ok_or_else(|| anyhow!("No item [{id}] in the plan"))?
                        }
                    }
                };
                let id = p.fresh_id();
                let status = if urgent || cur.is_none() { "doing" } else { "todo" };
                if urgent {
                    for s in p.steps.iter_mut().filter(|s| s.status == "doing") {
                        s.status = "paused".into();
                    }
                }
                p.steps.insert(at, Step { id, text: text.clone(), status: status.into(), why: why.clone(), ext: ext.clone(), ..Step::default() });
                check_cap(&p, agent)?;
                p.updated_at = Some(store::now());
                p.updated_by = Some(by.into());
                m.plan = p;
                Ok(vec![format!("добавлен пункт {id}{}: {}{reason}", if urgent { " (срочно, сейчас)" } else { "" }, store::clip(&text, 120))])
            })?
        }
        _ => bail!("Tool {name} is not available"),
    };
    touched(desk, pid, agent);
    if *agent == Agent::Curator {
        super::super::decisions::sync_plan(desk, pid);
    }
    notify_plan(desk, pid, agent, &notes).await;
    let plan = store.get(pid, agent).plan;
    let mut out = json!({ "ok": true, "changes": notes, "plan": plan_json(&plan, agent) });
    crate::ext::plan_changed(desk, pid, agent, &plan, &mut out);
    Ok(out)
}

/// `read_history`: ходы прежнего разговора по номерам или поиску, ответ не больше `max_chars`.
async fn read_history(desk: &Desk, pid: &str, agent: &Agent, a: &Value) -> anyhow::Result<Value> {
    let m = desk.board.memory.get(pid, agent);
    let mut known: Vec<String> = m.parts.clone();
    if let Some(h) = &m.history_ref {
        known.retain(|p| p != &h.sdk);
        known.push(h.sdk.clone());
    }
    if known.is_empty() {
        bail!("No earlier conversation to read: this conversation was not restarted with a handoff");
    }
    let sdk = match str_arg(a, "part") {
        Some(p) if known.iter().any(|k| k == p) => p.to_string(),
        Some(p) => bail!("Conversation {p} is not one of your earlier parts: {}", known.join(", ")),
        None => known.last().cloned().unwrap_or_default(),
    };
    let cwd = m.history_ref.as_ref().filter(|h| h.sdk == sdk).map(|h| h.cwd.clone()).unwrap_or_default();
    let items = load_items(desk, &sdk, &cwd).await;
    let turns = desk_claude::digest::turns(&items);
    let n = |k: &str| a.get(k).and_then(Value::as_u64).map(|x| x as usize);
    let max = n("max_chars").unwrap_or(READ_HISTORY_DEFAULT).clamp(500, READ_HISTORY_MAX);
    let r = desk_claude::digest::read(&turns, n("from"), n("to"), str_arg(a, "query"), max);
    Ok(json!({
        "conversation": sdk,
        "totalTurns": r.total,
        "turns": r.turns.iter().map(|(n, text)| json!({ "n": n, "text": text })).collect::<Vec<_>>(),
        "truncated": r.truncated,
        "nextFrom": r.next_from,
        "parts": known,
    }))
}
