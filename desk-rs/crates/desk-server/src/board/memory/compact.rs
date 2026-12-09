//! Сжатие записок: записки сверх бюджета ([`SECTION_BUDGET`], [`STATE_BUDGET`]) или ожидаемая
//! задача ушла в Done — дешёвая модель снимка видит записки целиком (без журнала доски и раздела о
//! хозяине) и доску, выкидывает устаревшее и дубли. Вычищенное — в архив рядом с записками. Нет
//! модели или ответ негодный — запасной путь: от раздела остаются свежие строки в пределах бюджета.

use super::*;

/// Разделы, которые сжимаются и считаются в бюджет: все из [`SECTIONS`], кроме журнала доски
/// (он ограничен числом строк). Раздел о хозяине и свои разделы владельца сюда не входят.
fn compactable(secs: &[(String, String)]) -> Vec<(String, String)> {
    SECTIONS
        .iter()
        .filter(|(_, t)| *t != JOURNAL)
        .filter_map(|(_, t)| secs.iter().find(|(h, _)| h.eq_ignore_ascii_case(t)).map(|(_, b)| (t.to_string(), b.trim().to_string())))
        .filter(|(_, b)| !b.is_empty())
        .collect()
}

/// Записки сверх бюджета: раздел длиннее [`SECTION_BUDGET`] или все вместе длиннее [`STATE_BUDGET`].
pub fn over_budget(state: &str) -> bool {
    let secs = compactable(&parse(state));
    let lens: Vec<usize> = secs.iter().map(|(_, b)| b.chars().count()).collect();
    lens.iter().any(|n| *n > SECTION_BUDGET) || lens.iter().sum::<usize>() > STATE_BUDGET
}

/// Строки сжимаемых разделов `old`, которых нет нигде в `new` (по разделам, для архива).
pub(super) fn removed_lines(old: &[(String, String)], new: &[(String, String)]) -> String {
    let new = compactable(new);
    let kept: HashSet<&str> = new.iter().flat_map(|(_, b)| b.lines().map(str::trim)).collect();
    compactable(old)
        .into_iter()
        .filter_map(|(h, b)| {
            let gone: Vec<&str> = b.lines().map(str::trim).filter(|l| !l.is_empty() && !kept.contains(*l)).collect();
            (!gone.is_empty()).then(|| format!("### {h}\n{}", gone.join("\n")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Номера задач `#N`, упомянутые в тексте.
fn task_refs(text: &str) -> Vec<u64> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"#(\d{1,5})\b").unwrap());
    let mut out: Vec<u64> = re.captures_iter(text).filter_map(|c| c[1].parse().ok()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Ждут ли записки задачу `#n` (разделы «Waiting for» и «Next step»).
pub fn waits_for(state: &str, n: u64) -> bool {
    parse(state)
        .iter()
        .filter(|(h, _)| section_title(h).is_some_and(|t| t == SECTIONS[2].1 || t == SECTIONS[3].1))
        .any(|(_, b)| task_refs(b).contains(&n))
}

/// Задание модели сжатия (записки читают только модели — по-английски).
pub(crate) fn compact_system(who: &str) -> String {
    let wanted: Vec<String> = SECTIONS.iter().filter(|(_, t)| *t != JOURNAL).map(|(_, t)| format!("## {t}")).collect();
    format!(
        "You compact the working notes of {who} in S.L.V.S.: they grew too long. You get the FULL notes, the status of the tasks they mention and the board now. Return ONLY markdown with sections (headings exactly these): {}. \
Drop what is outdated: items about tasks that are done, waits that are fulfilled, finished waves, superseded next steps, stale dates; merge duplicates into one line. \
Keep the owner's goal, decisions and agreements, important paths, commands and task numbers (#N) exactly as written. \
One fact per line «- …», in English, do not invent. Each section at most {SECTION_BUDGET} characters, all together at most {STATE_BUDGET}. Leave a section empty if nothing in it is current.",
        wanted.join(", ")
    )
}

/// Вход модели сжатия: записки целиком (сжимаемые разделы), состояние упомянутых задач, доска.
fn compact_prompt(desk: &Desk, pid: &str, notes: &[(String, String)]) -> String {
    let text = notes.iter().map(|(h, b)| format!("## {h}\n{b}")).collect::<Vec<_>>().join("\n\n");
    let b = desk.board.get(pid);
    let refs: Vec<String> = task_refs(&text)
        .into_iter()
        .filter_map(|n| b.tasks.iter().find(|t| t.number == n))
        .map(|t| format!("- #{} «{}»: {}", t.number, store::clip(&t.title, 80), if t.status == "done" { "DONE" } else { t.status.as_str() }))
        .collect();
    format!(
        "NOTES (full):\n{text}\n\nTASKS MENTIONED IN THE NOTES:\n{}\n\nBOARD NOW (live tasks):\n{}",
        if refs.is_empty() { "-".to_string() } else { refs.join("\n") },
        handoff::board_snapshot(desk, pid)
    )
}

/// Записки сверх бюджета — сжать в фоне (если память включена и сжатие ещё не идёт).
pub fn maybe_compact(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) {
    if desk.config().board.memory.enabled && over_budget(&desk.board.memory.state(pid, agent)) {
        spawn_compact(desk, pid, agent, why);
    }
}

pub fn spawn_compact(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) {
    let (d, p, a, w) = (desk.clone(), pid.to_string(), agent.clone(), why.to_string());
    tokio::spawn(async move {
        // Снимок и сжатие одних записок не идут одновременно: подождать снимок (не дольше 2 минут).
        for _ in 0..240 {
            if !checkpoint::running().lock().unwrap().contains(&a.key(&p)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if let Err(e) = compact(&d, &p, &a, &w).await {
            tracing::info!("доска {p}: сжатие записок {a:?}: {e:#}");
        }
    });
}

/// Сжать записки моделью снимка; при ошибке — запасная обрезка (свежие строки разделов в пределах
/// бюджета) и `checkpoint_error`. `Ok(false)` — сжатие уже идёт или записки пусты.
pub async fn compact(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) -> anyhow::Result<bool> {
    let key = agent.key(pid);
    if !checkpoint::running().lock().unwrap().insert(key.clone()) {
        return Ok(false);
    }
    let r = compact_inner(desk, pid, agent, why).await;
    let r = match r {
        Err(e) => {
            if let Err(fe) = clip_to_budget(desk, pid, agent, &format!("сжатие без модели ({why})")) {
                tracing::warn!("доска {pid}: запасная обрезка записок {agent:?}: {fe:#}");
            }
            desk.board.memory.update(pid, agent, |m| m.checkpoint_error = Some(store::clip(&format!("сжатие: {e:#}"), 300)));
            Err(e)
        }
        ok => ok,
    };
    checkpoint::running().lock().unwrap().remove(&key);
    super::super::session::changed(desk, pid);
    r
}

async fn compact_inner(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) -> anyhow::Result<bool> {
    let sent = compactable(&parse(&desk.board.memory.state(pid, agent)));
    if sent.is_empty() {
        return Ok(false);
    }
    let models = summarizer_models(desk, pid, agent).await;
    if models.is_empty() {
        bail!("нет доступной модели для сжатия");
    }
    let target = crate::cliproxy::cliproxy_target(&*desk.env)?;
    let system = compact_system(&checkpoint::who(agent));
    let user = compact_prompt(desk, pid, &sent);
    let mut errors = Vec::new();
    for m in &models {
        let body = json!({
            "model": m,
            "max_tokens": 2500,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
        });
        let text = match crate::model_router::spend_as(pid, "service/compact", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, Duration::from_secs(90))).await {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{m}: {e:#}"));
                continue;
            }
        };
        let fresh: Vec<(&'static str, String)> = parse(&text).into_iter().filter_map(|(h, b)| section_title(&h).filter(|t| *t != JOURNAL).map(|t| (t, b))).collect();
        if fresh.is_empty() {
            errors.push(format!("{m}: ответ без разделов"));
            continue;
        }
        apply(desk, pid, agent, &sent, &fresh, &format!("сжатие ({why})"))?;
        desk.board.memory.update(pid, agent, |mm| {
            mm.compacted_at = Some(store::now());
            mm.checkpoint_error = None;
        });
        tracing::info!("доска {pid}: записки {agent:?} сжаты ({why}) моделью {m}");
        return Ok(true);
    }
    Err(anyhow!("{}", errors.join("; ")))
}

/// Записать ответ сжатия: раздел, который агент поменял, пока модель думала, остаётся как есть;
/// раздела нет в ответе — тоже. Сверх [`SECTION_BUDGET`] — свежие строки. Ушедшее — в архив.
fn apply(desk: &Desk, pid: &str, agent: &Agent, sent: &[(String, String)], fresh: &[(&'static str, String)], why: &str) -> anyhow::Result<()> {
    let mut gone = String::new();
    desk.board.memory.edit_state(pid, agent, Some("compaction"), |secs| {
        let old = secs.clone();
        for (t, b) in fresh {
            let now = secs.iter().find(|(h, _)| h.eq_ignore_ascii_case(t)).map(|(_, b)| b.trim().to_string()).unwrap_or_default();
            let was = sent.iter().find(|(h, _)| h == t).map(|(_, b)| b.as_str()).unwrap_or("");
            if now != was {
                continue;
            }
            let _ = set_section(secs, t, &clip_lines_tail(b, SECTION_BUDGET).0, false);
        }
        gone = removed_lines(&old, secs);
    })?;
    desk.board.memory.add_archive(pid, agent, why, &gone)
}

/// Запасной путь: от каждого сжимаемого раздела — свежие строки в пределах [`SECTION_BUDGET`]
/// (по границе строки), срезанное — в архив.
pub fn clip_to_budget(desk: &Desk, pid: &str, agent: &Agent, why: &str) -> anyhow::Result<()> {
    let mut gone = String::new();
    desk.board.memory.edit_state(pid, agent, Some("compaction"), |secs| {
        let old = secs.clone();
        for (t, b) in compactable(secs) {
            let (kept, cut) = clip_lines_tail(&b, SECTION_BUDGET);
            if !cut.is_empty() {
                let _ = set_section(secs, &t, &kept, false);
            }
        }
        gone = removed_lines(&old, secs);
    })?;
    desk.board.memory.add_archive(pid, agent, why, &gone)
}

/// Задача ушла в Done: её записки — в архив; записки куратора и живых задач, которые её ждут
/// (`#N` в «Waiting for» / «Next step»), сжимаются.
pub fn on_task_done(desk: &Arc<Desk>, pid: &str, task_id: &str) {
    if !desk.config().board.memory.enabled {
        return;
    }
    if let Err(e) = desk.board.memory.archive_task(pid, task_id) {
        tracing::warn!("доска {pid}: записки задачи {task_id} не ушли в архив: {e:#}");
    }
    let b = desk.board.get(pid);
    let Some(n) = b.task(task_id).map(|t| t.number) else { return };
    let mut agents = vec![Agent::Curator];
    agents.extend(b.tasks.iter().filter(|t| t.status != "done" && t.id != task_id).map(|t| Agent::Task(t.id.clone())));
    for a in agents {
        if waits_for(&desk.board.memory.state(pid, &a), n) {
            spawn_compact(desk, pid, &a, &format!("#{n} ушла в Done"));
        }
    }
}
