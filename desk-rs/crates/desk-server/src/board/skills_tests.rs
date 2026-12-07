use super::*;
use serde_json::json;

use super::super::skill_usage::{self, Ctx, ModelUse, Usage};

const VERIFY_MD: &str = "---\nname: verify\ndescription: >-\n  Checks that a change actually works before calling it done. Use when an\n  implementation is finished.\n---\n\n# Verify\n\n1. Pick the smallest command that would fail if the change were wrong.\n2. Run it. Read the exit code and the output.\n3. Report the command, the exit code, and the failure if there is one.\n4. Do not describe the change as done while the command is failing or was not run.\n";
const BUGFIX_MD: &str = "---\nname: bug-fix\ndescription: Исправить баг по шагам — разобрать причину, воспроизвести тестом, исправить, проверить.\n---\n\n# Баг\n\n## 1. Разбор\n\n- Запиши симптом.\n- Реши, баг ли это.\n- Найди код.\n\n## 2. Воспроизведение\n\n- Сначала тест, который падает.\n\n```bash\n- не пункт\n```\n\n## 3. Правка\n\n- Наименьшая правка.\n";

fn meta(md: &str, path: &str) -> SkillMeta {
    let (name, description, body) = parse_skill(md);
    SkillMeta { name: name.unwrap(), description, source: "repo".into(), path: path.into(), body, repo: None }
}

fn skills() -> Vec<SkillMeta> {
    vec![meta(VERIFY_MD, "/r/.claude/skills/verify/SKILL.md"), meta(BUGFIX_MD, "/r/.claude/skills/bug-fix/SKILL.md")]
}

fn task(title: &str, description: &str) -> Task {
    Task { title: title.into(), description: description.into(), ..Default::default() }
}

#[test]
fn frontmatter_and_condensed_checklist() {
    let v = meta(VERIFY_MD, "p");
    assert_eq!(v.name, "verify");
    assert!(v.description.starts_with("Checks that a change") && v.description.contains("is finished."), "{}", v.description);
    let c = condense(&v.body);
    assert_eq!(c.lines().count(), 4, "{c}");
    assert!(c.starts_with("- Pick the smallest command"));
    let b = condense(&meta(BUGFIX_MD, "p").body);
    // Не больше двух пунктов на раздел, с заголовком раздела; код не считается.
    assert_eq!(b.lines().count(), 4, "{b}");
    assert!(b.contains("- Разбор: Запиши симптом.") && !b.contains("Найди код") && b.contains("- Правка: Наименьшая правка.") && !b.contains("не пункт"), "{b}");
}

#[test]
fn bug_task_trigger() {
    assert!(is_bug_task(&task("Баг: падает загрузка", "")));
    assert!(is_bug_task(&task("Fix crash on start", "")));
    assert!(is_bug_task(&task("Экспорт не работает", "")));
    assert!(!is_bug_task(&task("Добавить prefix в меню", "")), "fix внутри слова — не баг");
    assert!(!is_bug_task(&task("Новая витрина оружия", "сделать красиво")));
    // Трекер Redmine — вторая строка описания.
    assert!(is_bug_task(&task("#12 Витрина", "Задача Redmine #12: https://r/issues/12\nОшибка, статус «Новая», приоритет Нормальный.\n\nтекст")));
    assert!(!is_bug_task(&task("#13 Витрина", "Задача Redmine #13: https://r/issues/13\nФича, статус «Новая», приоритет Нормальный.")));
    assert!(is_bug_task(&task("Витрина", "labels: ui, bug")));
}

#[test]
fn injection_by_phase_and_model_setting() {
    let s = skills();
    let plain = task("Новая витрина", "");
    let bug = task("Баг: витрина падает", "");
    let none = json!({});
    // По умолчанию — только не Claude.
    let gpt = build_note(&s, &none, "review", &plain, Some("cursor/gpt-5")).unwrap();
    assert!(gpt.contains("«verify»") && gpt.contains("Pick the smallest command") && !gpt.contains("«bug-fix»"), "{gpt}");
    assert!(!gpt.contains("Skill tool") && !gpt.contains("Claude"), "нейтральная формулировка");
    assert!(build_note(&s, &none, "review", &plain, Some("opus")).is_none());
    assert!(build_note(&s, &none, "review", &plain, Some("bothub/claude-sonnet-4-5")).is_none());
    assert!(build_note(&s, &none, "review", &plain, None).is_none(), "без модели — Claude Code");
    // bug-fix — на Planning/Running задач-багов, verify — нет.
    let p = build_note(&s, &none, "planning", &bug, Some("gemini-2.5-pro")).unwrap();
    assert!(p.contains("«bug-fix»") && p.contains("Запиши симптом") && !p.contains("«verify»"), "{p}");
    assert!(build_note(&s, &none, "planning", &plain, Some("gemini-2.5-pro")).is_none());
    assert!(build_note(&s, &none, "running", &bug, Some("grok-4")).is_some());
    // Всем моделям / выкл.
    let all = json!({ "injectEssentialSkills": "all" });
    assert!(build_note(&s, &all, "review", &plain, Some("opus")).is_some());
    let off = json!({ "injectEssentialSkills": "off" });
    assert!(build_note(&s, &off, "review", &plain, Some("gpt-5")).is_none());
    // Не важный — молчит; свой чек-лист и триггер по ключевым словам.
    let e = json!({ "skillSettings": { "verify": { "essential": false } } });
    assert!(build_note(&s, &e, "review", &plain, Some("gpt-5")).is_none());
    let e = json!({ "skillSettings": { "verify": { "checklist": "- прогони тесты", "phases": ["running"], "keywords": ["витрин"] } } });
    let r = build_note(&s, &e, "running", &plain, Some("gpt-5")).unwrap();
    assert!(r.contains("- прогони тесты") && !r.contains("Pick the smallest"), "{r}");
    assert!(build_note(&s, &e, "review", &plain, Some("gpt-5")).is_none());
    assert!(build_note(&s, &e, "running", &task("Меню", ""), Some("gpt-5")).is_none());
}

#[test]
fn settings_round_trip() {
    let s = skills();
    // Пусто — всё по умолчанию, в запись ничего не пишется.
    assert_eq!(settings_json(&s, &json!({})), json!({}));
    let entry = json!({ "skillSettings": {
        "verify": { "essential": false, "checklist": "- своё" },
        "bug-fix": { "phases": ["review"], "keywords": ["краш"], "bugOnly": false },
    } });
    let out = settings_json(&s, &entry);
    assert_eq!(out["verify"], json!({ "essential": false, "checklist": "- своё" }));
    assert_eq!(out["bug-fix"], json!({ "phases": ["review"], "keywords": ["краш"], "bugOnly": false }));
    let again = json!({ "skillSettings": out });
    for m in &s {
        assert_eq!(conf(m, &entry), conf(m, &again), "{}", m.name);
    }
    let v = conf(&s[0], &again);
    assert!(!v.essential && v.essential_default && v.checklist_custom && v.checklist_default.contains("Pick the smallest"));
    assert_eq!(Mode::parse(&json!("all")).as_str(), "all");
    assert_eq!(Mode::parse(&Value::Null), Mode::NonClaude);
}

// ---------- транскрипты ----------

fn line(v: Value) -> String {
    v.to_string()
}

fn user(ts: &str, text: &str) -> String {
    line(json!({ "type": "user", "timestamp": ts, "cwd": "/w", "message": { "role": "user", "content": text } }))
}

fn skill_call(ts: &str, id: &str, model: &str, skill: &str) -> String {
    line(json!({ "type": "assistant", "timestamp": ts, "message": { "id": id, "model": model, "content": [{ "type": "tool_use", "id": format!("t{id}"), "name": "Skill", "input": { "skill": skill } }] } }))
}

fn say(ts: &str, id: &str, model: &str, text: &str) -> String {
    line(json!({ "type": "assistant", "timestamp": ts, "message": { "id": id, "model": model, "content": [{ "type": "text", "text": text }] } }))
}

#[test]
fn transcript_skill_calls_and_verify_misses() {
    let t = [
        user("2026-01-01T00:00:00Z", "Фаза Planning. Баг: падает экспорт"),
        skill_call("2026-01-01T00:00:01Z", "m1", "gpt-5", "bug-fix"),
        say("2026-01-01T00:00:02Z", "m2", "gpt-5", "план"),
        user("2026-01-01T00:01:00Z", "Фаза Review. Проверь свою работу"),
        say("2026-01-01T00:01:01Z", "m3", "gpt-5", "всё\nИТОГ: готово"),
        user("2026-01-01T00:02:00Z", "<command-name>/verify</command-name>"),
        user("2026-01-01T00:03:00Z", "Фаза Review. ещё раз"),
        skill_call("2026-01-01T00:03:01Z", "m4", "gpt-5", "anthropic-skills:verify"),
        say("2026-01-01T00:03:02Z", "m5", "gpt-5", "ИТОГ: готово"),
    ]
    .join("\n");
    let u = skill_usage::parse(&t, "");
    assert_eq!(u.model, "gpt-5");
    assert_eq!(u.skills, vec!["bug-fix", "verify"]);
    assert_eq!(u.owner, vec!["verify"]);
    assert_eq!((u.claims, u.claims_unverified), (2, 1), "первый вердикт без verify");
    assert!(u.first_text.starts_with("Фаза Planning") && u.cwd.as_deref() == Some("/w"));
    // Срок: только поздние строки.
    let late = skill_usage::parse(&t, "2026-01-01T00:02:30Z");
    assert_eq!((late.skills.len(), late.claims, late.claims_unverified), (1, 1, 0));

    let s = skills();
    let mut usage = Usage::default();
    usage.add(&u, &Ctx::new(&s, "Баг: падает экспорт", true));
    let quiet = skill_usage::parse(&[user("2026-01-01T00:00:00Z", "Баг: краш"), say("2026-01-01T00:00:01Z", "x", "opus", "ИТОГ: готово")].join("\n"), "");
    usage.add(&quiet, &Ctx::new(&s, "Баг: краш", true));
    let g: &ModelUse = &usage.models["gpt-5"];
    assert_eq!((g.sessions, g.skill_calls, g.owner_calls, g.verify_expected, g.verify_missed, g.bug_tasks, g.bug_missed), (1, 2, 1, 2, 1, 1, 0));
    assert_eq!(g.top["verify"], 1);
    let o = &usage.models["opus"];
    assert_eq!((o.skill_calls, o.verify_missed, o.bug_missed, o.missed), (0, 1, 1, 2));
    let j = usage.to_json();
    assert_eq!(j["providers"].as_array().unwrap().len(), 2);
    assert_eq!(usage.total.sessions, 2);
}

#[test]
fn keyword_expectation_skips_common_words() {
    let mk = |n: &str, d: &str| SkillMeta { name: n.into(), description: d.into(), source: "repo".into(), path: String::new(), body: String::new(), repo: None };
    let s = vec![
        mk("shader-basics", "Use when implementing shaders in Godot — shader language, visual shaders, post-processing"),
        mk("audio-system", "Use when implementing audio in Godot — buses, spatial audio, music"),
        mk("physics-system", "Use when working with physics in Godot — bodies, collision shapes, raycasting"),
        mk("level-design", "Level design principles in Godot: pacing, landmarks, arenas"),
        mk("verify", "Checks that a change works"),
    ];
    let ctx = Ctx::new(&s, "Сделать post-processing shaders для воды", false);
    assert_eq!(ctx.matching(), vec!["shader-basics"]);
    // «Godot» есть у всех — по нему одному не срабатывает.
    assert!(Ctx::new(&s, "Godot implementing переход", false).matching().is_empty());
}

// ---------- сквозное: сообщение фазы, системный промпт не меняется ----------

use super::super::tests::{env_with, settle};

fn write_skill(repo: &std::path::Path, name: &str, md: &str) {
    let d = repo.join(".claude/skills").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("SKILL.md"), md).unwrap();
}

#[tokio::test]
async fn phase_message_gets_checklist_and_system_prompt_stays() {
    let e = env_with("merge", 1);
    write_skill(&e.repo, "bug-fix", BUGFIX_MD);
    write_skill(&e.repo, "verify", VERIFY_MD);
    let d = &e.desk;
    // По умолчанию (только не Claude) у opus — ничего.
    let a = super::super::engine::create_task(d, "mega", super::super::tests::new_task("Баг: падает экспорт")).await.unwrap();
    super::super::engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let first = e.fake.sent_to("s0");
    assert!(first[0].contains("Phase Planning") && !first[0].contains("Required project steps"), "{first:?}");
    let append_before = e.fake.created.lock().unwrap()[0].setup.append.clone();
    // Всем моделям — чек-лист bug-fix в сообщении фазы следующей задачи, системный промпт тот же.
    crate::project_store::save_store(&d.paths.data_dir, &json!({ "projects": [{ "id": "mega", "name": "Mega", "injectEssentialSkills": "all" }] })).unwrap();
    e.fake.set_status("s0", crate::claude_api::SessionStatus::Running);
    e.fake.finish_turn("s0", "план");
    settle().await;
    super::super::engine::move_task(d, "mega", &a.id, "move_to_running", true).await.unwrap();
    let sent = e.fake.sent_to("s0");
    let running = sent.iter().find(|t| t.contains("Phase Running")).expect("Running");
    assert!(running.contains("«bug-fix»") && running.contains("Запиши симптом") && !running.contains("«verify»"), "{running}");
    let created = e.fake.created.lock().unwrap();
    for c in created.iter() {
        assert!(!c.setup.append.contains("Required project steps") && !c.setup.append.contains("Запиши симптом"));
    }
    assert_eq!(created[0].setup.append, append_before);
    assert!(super::super::tests::task(&e, &a.id).history.iter().any(|h| h.kind == "skills"));
}

/// Замер по настоящим транскриптам: `SLVS_SKILLS_DIR=~/.claude/projects SLVS_SKILLS_HARNESS=<харнес>
/// cargo test … measure_skill_use -- --ignored --nocapture`. Скиллы сессии — из `.claude/skills` её
/// папки (`cwd`) и харнеса; задача — первое сообщение.
#[test]
#[ignore]
fn measure_skill_use() {
    let Ok(dir) = std::env::var("SLVS_SKILLS_DIR") else { return };
    let harness: Vec<SkillMeta> = std::env::var("SLVS_SKILLS_HARNESS").map(|h| skills_in(std::path::Path::new(&h), "harness")).unwrap_or_default();
    let mut files = Vec::new();
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                files.push(p);
            }
        }
    }
    let mut usage = Usage::default();
    let mut bug_sessions = 0;
    let mut matched: std::collections::BTreeMap<String, u32> = Default::default();
    for f in &files {
        let u = skill_usage::parse(&std::fs::read_to_string(f).unwrap_or_default(), "");
        let mut s = u.cwd.as_deref().map(|c| skills_in(std::path::Path::new(c), "repo")).unwrap_or_default();
        for h in &harness {
            if !s.iter().any(|x| x.name == h.name) {
                s.push(h.clone());
            }
        }
        let head: String = u.first_text.chars().take(300).collect();
        let bug = is_bug_text(&head);
        bug_sessions += u32::from(bug);
        let ctx = Ctx::new(&s, &u.first_text.chars().take(2000).collect::<String>(), bug);
        for n in ctx.matching() {
            *matched.entry(n.to_string()).or_insert(0u32) += 1;
        }
        usage.add(&u, &ctx);
    }
    println!("файлов {}, сессий-багов {bug_sessions}, по ключевым словам: {matched:?}\n{}", files.len(), serde_json::to_string_pretty(&usage.to_json()).unwrap());
}
