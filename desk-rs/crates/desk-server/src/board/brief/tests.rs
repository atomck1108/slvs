//! Знания проекта: карта из манифестов и CI, уроки без повторов, справка в промпте и её цена.

use std::path::Path;

use serde_json::json;

use super::*;
use crate::board::tests::{env_with, new_task, settle};
use crate::board::{engine, project_ctx};

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn fake_repo(root: &Path) {
    write(&root.join("core/Cargo.toml"), "[workspace]\n");
    write(&root.join("core/src/lib.rs"), "");
    write(&root.join("ui/web/package.json"), r#"{"scripts":{"build":"vite build","test":"vitest","typecheck":"tsc","fmt":"prettier"}}"#);
    write(&root.join("ui/yarn.lock"), "");
    write(&root.join(".github/workflows/ci.yml"), "jobs:\n  t:\n    steps:\n      - run: cargo test --workspace\n      - run: echo hi\n      - run: |\n");
    write(&root.join("AGENTS.md"), "# Правила\n\nКоммиты по-русски.\n");
    write(&root.join("node_modules/x/index.js"), "");
}

#[test]
fn map_finds_build_ci_and_conventions_within_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    fake_repo(tmp.path());
    let root = tmp.path();
    let build = build_commands(root);
    assert!(build.iter().any(|l| l.contains("core: Rust") && l.contains("cd core && cargo build")), "{build:?}");
    assert!(build.iter().any(|l| l.contains("ui/web: JS") && l.contains("`yarn test`") && l.contains("`yarn typecheck`") && !l.contains("fmt")), "{build:?}");
    assert_eq!(ci_commands(root), vec!["ci.yml: `cargo test --workspace`".to_string()]);
    assert!(conventions(root).contains("Коммиты по-русски"));
    let s = structure(root);
    assert!(s.contains("core/") && !s.contains("node_modules"), "{s}");
    // CLAUDE.md с @AGENTS.md: оба Claude Code грузит сам — в справку не дублируются.
    write(&root.join("CLAUDE.md"), "@AGENTS.md\n");
    let c = conventions(root);
    assert!(c.contains("loads the repository CLAUDE.md itself") && !c.contains("Коммиты"), "{c}");
    // Большая структура обрезается.
    for i in 0..200 {
        write(&root.join(format!("many/d{i:03}/f.txt")), "");
    }
    assert!(structure(root).len() <= SECTION_CAP + 4);
}

#[tokio::test]
async fn lessons_dedupe_cap_and_parse() {
    assert_eq!(lessons_from("Сделано.\n- Урок: тесты web — только через yarn test\nконец", &[]), vec!["тесты web — только через yarn test".to_string()]);
    assert!(duplicate("Сборка desk-rs требует CARGO_TARGET_DIR", "сборка desk-rs требует общий CARGO_TARGET_DIR"));
    assert!(!duplicate("Сборка desk-rs требует CARGO_TARGET_DIR", "Скриншоты UI — Playwright на 375 и 1400"));
    let e = env_with("merge", 3);
    let d = &e.desk;
    assert_eq!(add_lessons(d, "mega", Some("t1"), &["Сборка desk-rs требует CARGO_TARGET_DIR".into()]).await, 1);
    add_lessons(d, "mega", Some("t2"), &["сборка desk-rs требует общий CARGO_TARGET_DIR".into()]).await;
    let b = load(d, "mega");
    assert_eq!(b.lessons.len(), 1, "повтор заменил старый");
    assert_eq!(b.lessons[0].task.as_deref(), Some("t2"));
    for i in 0..30 {
        add_lessons(d, "mega", None, &[format!("урок номер {i} про модуль m{i} и его особенности")]).await;
    }
    let b = load(d, "mega");
    assert_eq!(b.lessons.len(), LESSONS_CAP);
    assert!(b.lessons.last().unwrap().text.contains("номер 29") && !b.lessons.iter().any(|l| l.text.contains("номер 0 ")), "старые уходят");
    // Повторённый урок тяжелее: его не вытесняют свежие одиночные.
    let cargo = b.lessons.iter().find(|l| l.text.contains("CARGO")).expect("повтор остался");
    assert_eq!(cargo.weight(), 2);
}

pub(crate) const TOPICS: [&str; 10] = [
    "Окно Tauri на Linux снимается через WEBKIT_INSPECTOR_HTTP_SERVER, скриншот Xvfb чёрный",
    "Ключи CLIProxy стенд читает из keys.env в домашнем каталоге",
    "Порт для подделки держи привязанным без listen, иначе его займёт сосед",
    "Облачко подсказки живёт несколько секунд, снимок WebGL идёт минуту",
    "Проверки панели запускаются командой yarn test внутри каталога workspaCE",
    "Python3 из AppImage падает: PYTHONHOME указывает в mount",
    "Второй worktree с тем же CARGO_TARGET_DIR запускает чужие тесты",
    "Без projects в конфиге стенда главный проект получает id bothub",
    "Тест actions_tests иногда мигает и на чистой ветке — перезапусти",
    "Записки куратора вне SECTIONS render сохраняет, checkpoint не трогает",
];
/// Пересказ урока 4: по словам не повтор (другие формы слов), по смыслу — тот же.
pub(crate) const PARAPHRASE: &str = "Проверку панелей запускать командой yarn test внутри каталога workspaCE";

/// Без эмбеддингов (нет ключа BotHub) — как раньше: все уроки в промпте, пересказ становится вторым уроком.
#[tokio::test]
async fn without_embeddings_all_lessons_and_word_duplicates_only() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    for t in TOPICS {
        add_lessons(d, "mega", None, &[t.to_string()]).await;
    }
    assert!(!duplicate(TOPICS[4], PARAPHRASE), "по словам пересказ не повтор");
    add_lessons(d, "mega", None, &[PARAPHRASE.to_string()]).await;
    let b = load(d, "mega");
    assert_eq!(b.lessons.len(), 11);
    assert!(pick_lessons(d, "mega", &b.lessons, "скриншот окна Tauri").await.is_none());
    let ctx = project_ctx(&d.config(), "mega").unwrap();
    let text = block(d, &ctx, true, "скриншот окна Tauri", crate::board::prompt_tier::Tier::Detailed).await;
    assert!(TOPICS.iter().all(|t| text.contains(t)) && text.contains("Lessons from past tasks:\n"), "{text}");
    assert!(!vectors_path(d, "mega").exists(), "без эмбеддингов векторов нет");
    // Сильной модели без эмбеддингов — не все, а LESSONS_SHORT самых повторяемых (при равенстве — новые).
    update(d, "mega", |b| b.lessons[0].weight = 3).unwrap();
    let short = block(d, &ctx, true, "скриншот окна Tauri", crate::board::prompt_tier::Tier::Short).await;
    let shown: Vec<&str> = TOPICS.iter().copied().chain([PARAPHRASE]).filter(|t| short.contains(*t)).collect();
    assert_eq!(shown, vec![TOPICS[0], TOPICS[8], TOPICS[9], PARAPHRASE], "{short}");
}

/// С эмбеддингами: в промпт — ближайшие по смыслу уроки, векторы кешируются, пересказ сливается с уроком.
#[tokio::test]
async fn with_embeddings_top_k_lessons_cached_vectors_and_meaning_duplicates() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let bag = std::sync::Arc::new(crate::embed::fake::Bag::default());
    crate::embed::set_for_tests(&d.paths.data_dir, bag.clone());
    for t in TOPICS {
        add_lessons(d, "mega", None, &[t.to_string()]).await;
    }
    assert_eq!(load(d, "mega").lessons.len(), TOPICS.len(), "разные уроки не слились");
    // Пересказ по смыслу — повтор: вес 2, нового урока нет, формулировка свежая.
    add_lessons(d, "mega", Some("t9"), &[PARAPHRASE.to_string()]).await;
    let b = load(d, "mega");
    assert_eq!(b.lessons.len(), TOPICS.len(), "почти дубль не добавлен");
    let merged = b.lessons.iter().find(|l| l.text == PARAPHRASE).expect("свежая формулировка");
    assert_eq!(merged.weight(), 2);
    assert!(!b.lessons.iter().any(|l| l.text == TOPICS[4]));

    // Top-k к задаче.
    let ctx = project_ctx(&d.config(), "mega").unwrap();
    let query = "Сделать скриншот окна Tauri на Linux под Xvfb";
    let text = block(d, &ctx, true, query, crate::board::prompt_tier::Tier::Detailed).await;
    assert!(text.contains(TOPICS[0]), "ближайший урок в промпте: {text}");
    assert!(text.contains(&format!("the {LESSONS_TOP} of {} closest", TOPICS.len())), "{text}");
    let shown = TOPICS.iter().chain([&PARAPHRASE]).filter(|t| text.contains(**t)).count();
    assert_eq!(shown, LESSONS_TOP, "не весь список");
    // Тот же запрос и те же уроки (подъём куратора после перезапуска) — отбор из памяти, без BotHub.
    let before = bag.texts();
    assert_eq!(block(d, &ctx, true, query, crate::board::prompt_tier::Tier::Detailed).await, text);
    assert_eq!(bag.texts(), before, "повторный отбор не ходит за эмбеддингами");
    // Другой запрос: векторы уроков из кеша, считается только запрос.
    block(d, &ctx, true, "Скриншот окна Tauri под Xvfb", crate::board::prompt_tier::Tier::Detailed).await;
    assert_eq!(bag.texts(), before + 1, "векторы уроков не пересчитываются без изменения текста");
    // Правка одного урока (перевод, #49) — один новый вектор (и запрос).
    update(d, "mega", |b| b.lessons[0].text = "The Tauri window on Linux is captured via WEBKIT_INSPECTOR_HTTP_SERVER".into()).unwrap();
    let before = bag.texts();
    block(d, &ctx, true, query, crate::board::prompt_tier::Tier::Detailed).await;
    assert_eq!(bag.texts(), before + 2);
    // Куратору — по открытым задачам доски.
    engine::create_task(d, "mega", new_task("Починить ключи CLIProxy на стенде")).await.unwrap();
    let q = curator_query(d, "mega");
    assert!(q.contains("CLIProxy"), "{q}");
    let cur = block(d, &ctx, false, &q, crate::board::prompt_tier::Tier::Detailed).await;
    assert!(cur.contains(TOPICS[1]) && cur.contains("closest"), "{cur}");
    // BotHub не отвечает: готовый отбор — из памяти, новый запрос — снова все уроки.
    crate::embed::set_for_tests(&d.paths.data_dir, std::sync::Arc::new(crate::embed::fake::Broken));
    assert_eq!(block(d, &ctx, false, &q, crate::board::prompt_tier::Tier::Detailed).await, cur);
    let all = block(d, &ctx, true, "Новый запрос без отбора", crate::board::prompt_tier::Tier::Detailed).await;
    assert!(all.contains("Lessons from past tasks:\n") && all.contains(TOPICS[9]), "{all}");
}

fn tokens(s: &str) -> usize {
    // Грубая оценка: ~4 байта на токен для смеси кода и английского, кириллица — дороже (2 байта на символ).
    s.len().div_ceil(4)
}

/// Справка — в системном промпте агента и куратора; выключается настройкой проекта. Печатает цену
/// первого хода агента (системное дополнение + сообщение фазы) с ней и без неё.
#[tokio::test]
async fn brief_goes_into_task_and_curator_prompts_and_can_be_off() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    fake_repo(&e.repo);
    let first_turn = |e: &crate::board::tests::Env| {
        let c = e.fake.created.lock().unwrap();
        let r = c.iter().rev().find(|r| r.task_key.is_some()).unwrap();
        let sent = e.fake.sent.lock().unwrap().last().unwrap().1.clone();
        (r.setup.append.clone(), sent)
    };
    let t = engine::create_task(&d, "mega", new_task("со знаниями")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let (with, msg) = first_turn(&e);
    assert!(with.contains(OPEN) && with.contains("cd core && cargo build") && with.contains("Final report: 1–3 new project lessons"), "{with}");
    let cur = crate::board::session::ensure_curator(&d, "mega", None).await.unwrap();
    let cr = e.fake.created.lock().unwrap().iter().find(|r| r.coordinator).unwrap().setup.append.clone();
    assert!(cr.contains(OPEN) && !cr.contains("report передай lessons"));
    let _ = cur;
    // Выключено настройкой проекта.
    write(&crate::project_store::store_file(&d.paths.data_dir), &json!({ "projects": [{ "id": "mega", "name": "Mega", "knowledge": false }] }).to_string());
    let t2 = engine::create_task(&d, "mega", new_task("без знаний")).await.unwrap();
    engine::move_task(&d, "mega", &t2.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let (without, msg2) = first_turn(&e);
    assert!(!without.contains(OPEN));
    let ctx = project_ctx(&d.config(), "mega").unwrap();
    let brief = render(&load(&d, "mega"), true);
    println!(
        "первый ход агента (оценка, байт/4): со справкой {} ток. (дополнение {} + сообщение {}), без — {} ток.; справка {} ток.; карта {} байт",
        tokens(&with) + tokens(&msg),
        tokens(&with),
        tokens(&msg),
        tokens(&without) + tokens(&msg2),
        tokens(&brief),
        build_map(&ctx).len()
    );
}

#[test]
fn new_lessons_marked_english_by_script() {
    let mut v = Vec::new();
    merge_lessons(&mut v, None, None, &["Build desk-rs with a shared CARGO_TARGET_DIR".into(), "Сборка web — только yarn".into()]);
    assert!(v[0].en && !v[0].needs_translation(), "английский урок не переводится");
    assert!(!v[1].en && v[1].needs_translation(), "русский урок ждёт перевода");
    // Переведённый урок с оставшейся кириллицей (название кнопки) повторно не переводится.
    let originals = vec![v[1].text.clone()];
    assert_eq!(apply_translations(&mut v, &originals, &["Build web only with yarn (button «Обновить»)".into()]), 1);
    assert!(v[1].en && !v[1].needs_translation() && v[1].text.starts_with("Build web"));
    assert_eq!(parse_translations("```json\n[\"a\", \"b\"]\n```", 2), Some(vec!["a".to_string(), "b".to_string()]));
    assert_eq!(parse_translations("[\"a\"]", 2), None, "не столько строк — не подставлять");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_lessons_translated_once() {
    let e = crate::board::tests::env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let d = &e.desk;
    let (url, seen) = crate::board::memory_tests::fake_proxy("[\"Build desk-rs with a shared CARGO_TARGET_DIR\", \"Run web tests only via yarn test\"]").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    // Как в brief.json до перехода: уроки по-русски, без признака `en`.
    update(d, "mega", |b| {
        for t in ["Сборка desk-rs требует общий CARGO_TARGET_DIR", "Already English lesson about bench", "Тесты web — только через yarn test"] {
            b.lessons.push(Lesson { at: store::now(), text: t.into(), ..Lesson::default() });
        }
    })
    .unwrap();
    assert_eq!(translate_lessons(d, "mega").await.unwrap(), 2);
    let b = load(d, "mega");
    let texts: Vec<&str> = b.lessons.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Build desk-rs with a shared CARGO_TARGET_DIR", "Already English lesson about bench", "Run web tests only via yarn test"]);
    assert!(b.lessons.iter().all(|l| !l.needs_translation()));
    assert_eq!(seen.lock().unwrap().len(), 1, "один вызов на все уроки");
    let raw = std::fs::read_to_string(path(d, "mega")).unwrap();
    assert!(raw.contains("\"en\": true"), "признак сохранён в brief.json: {raw}");
    // Второй раз переводить нечего: модель не зовётся.
    assert_eq!(translate_lessons(d, "mega").await.unwrap(), 0);
    assert_eq!(seen.lock().unwrap().len(), 1, "повторного перевода нет");
    // Справка в промпте — уже английская.
    assert!(!has_cyrillic(render(&b, true).split("Lessons from past tasks:").nth(1).unwrap()));
}
