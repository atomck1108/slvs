//! Компаньон куратора: настройки в DATA_DIR, правило тегов в промпте только при включении и
//! загруженной модели (встроенной нет), своя модель и движения переживают перезапуск (лежат
//! файлами), пульс доски на шине.

use axum::body::Body;
use axum::http::Request;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;
use crate::board::tests::{env_board, new_task, settle};
use crate::board::{engine, session};

const RULE: &str = "Companion avatar:";

fn glb(len: usize) -> Vec<u8> {
    let mut b = b"glTF".to_vec();
    b.extend(2u32.to_le_bytes());
    b.extend((len as u32).to_le_bytes());
    b.resize(len.max(20), 0);
    b
}

/// Наряд-заглушка `outfits/<name>.vrm` (настоящая модель тестам не нужна).
fn put_outfit(dd: &std::path::Path, name: &str) {
    let path = wardrobe::outfit_path(dd, name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, glb(64)).unwrap();
}

async fn call(app: &Router, req: Request<Body>) -> (u16, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[test]
fn names_and_glb_check() {
    assert_eq!(motion_name("Greeting.vrma").as_deref(), Some("greeting"));
    assert_eq!(motion_name("VRMA_02.vrma").as_deref(), Some("greeting"), "пакет VRoid — понятные имена");
    assert_eq!(motion_name("VRMA_07").as_deref(), Some("squat"));
    assert_eq!(motion_name("My Dance 2").as_deref(), Some("my_dance_2"));
    assert_eq!(motion_name("../../etc").as_deref(), Some("etc"), "путь не выходит из папки");
    assert_eq!(motion_name("..."), None);
    assert_eq!(motion_name(""), None);
    assert!(is_glb(&glb(64)));
    assert!(!is_glb(b"PK\x03\x04 zip, not glb at all"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curator_prompt_gets_rule_only_when_enabled() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600 } }));
    let d = &e.desk;
    session::ensure_curator(d, "mega", None).await.unwrap();
    let off = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert!(!off.contains(RULE), "{off}");
    // Персонаж задан, но компаньон выключен — промпт куратора тот же.
    let character = Settings { name: "Мира".into(), personality: "дерзкая".into(), speech: "на ты".into(), ..Default::default() };
    save(&d.paths.data_dir, &character).unwrap();
    session::restart_curator(d, "mega", "персонаж задан").await.unwrap();
    let still = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert_eq!(still, off, "выключенный компаньон не меняет промпт");

    save(&d.paths.data_dir, &Settings { enabled: true, ..character }).unwrap();
    session::restart_curator(d, "mega", "включён без модели").await.unwrap();
    let no_model = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert_eq!(no_model, off, "без модели компаньон выключен и промпт тот же");

    put_outfit(&d.paths.data_dir, "x");
    session::restart_curator(d, "mega", "компаньон включён").await.unwrap();
    let on = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert!(on.contains(RULE) && on.contains("[motion:NAME]") && on.contains("name: Мира") && on.contains("personality: дерзкая"), "{on}");
}

#[tokio::test]
async fn routes_toggle_and_store_files() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let app = routes().with_state(e.desk.clone());
    let (st, v) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!((st, v["enabled"].clone(), v["hasModel"].clone(), v["customModel"].clone(), v["outfit"].clone()), (200, json!(false), json!(false), Value::Null, Value::Null));

    let on = || Request::post("/api/companion").body(Body::from(r#"{"enabled":true}"#)).unwrap();
    let (st, v) = call(&app, on()).await;
    assert_eq!((st, v["error"].as_str().unwrap_or_default().contains(".vrm")), (400, true), "без модели не включается: {v}");
    assert!(!load(&e.desk.paths.data_dir).enabled, "отказ ничего не записал");

    let (st, _) = call(&app, Request::put("/api/companion/model?name=me.vrm").body(Body::from(b"not a model".to_vec())).unwrap()).await;
    assert_eq!(st, 400, "не glTF — отказ");
    let (st, v) = call(&app, Request::put("/api/companion/model?name=me.vrm").body(Body::from(glb(128))).unwrap()).await;
    assert_eq!((st, v["customModel"].clone(), v["hasModel"].clone()), (200, json!({ "name": "me.vrm", "size": 128 }), json!(true)));
    let (st, v) = call(&app, on()).await;
    assert_eq!((st, v["enabled"].clone()), (200, json!(true)));

    let (st, v) = call(&app, Request::put("/api/companion/motions/Greeting.vrma").body(Body::from(glb(64))).unwrap()).await;
    assert_eq!((st, v["uploadedMotions"].clone()), (200, json!(["greeting"])));
    assert!(prompt_block(&e.desk.paths.data_dir, "").contains("crawl, greeting"), "загруженное движение — в правиле");

    // «Перезапуск сервера»: всё читается заново с диска.
    let fresh = view(&e.desk.paths.data_dir);
    assert_eq!(fresh["enabled"], json!(true));
    assert_eq!(fresh["customModel"]["name"], "me.vrm");
    let res = app.clone().oneshot(Request::get("/api/companion/model").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().len(), 128);

    let (st, v) = call(&app, Request::delete("/api/companion/model").body(Body::empty()).unwrap()).await;
    assert_eq!((st, v["customModel"].clone(), v["enabled"].clone(), v["hasModel"].clone()), (200, Value::Null, json!(false), json!(false)), "последняя модель удалена — выключен");
    assert!(!load(&e.desk.paths.data_dir).enabled, "выключение записано в настройки");
    let (st, _) = call(&app, Request::get("/api/companion/model").body(Body::empty()).unwrap()).await;
    assert_eq!(st, 404, "своей модели нет");
    let (_, v) = call(&app, Request::delete("/api/companion/motions/greeting").body(Body::empty()).unwrap()).await;
    assert_eq!(v["uploadedMotions"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn board_pulse_goes_to_bus() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600 } }));
    let d = &e.desk;
    let mut rx = d.bus.subscribe();
    let t = engine::create_task(d, "mega", new_task("пульс")).await.unwrap();
    engine::move_task(d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    d.board.update_task("mega", &t.id, |t| t.phase_status = Some("failed".into())).unwrap();
    let mut kinds = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let DeskEvent::BoardPulse { project, task, kind, number, .. } = ev {
            assert_eq!((project.as_str(), task.as_str(), number), ("mega", t.id.as_str(), t.number));
            kinds.push(kind);
        }
    }
    assert!(kinds.contains(&crate::board::PulseKind::Working), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&crate::board::PulseKind::Failed), "{kinds:?}");
}

// ---------- характер, симпатия, наряды ----------

use chrono::{Duration as Days, TimeZone, Utc};
use crate::claude_api::OutgoingMessage;

fn at(day: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
}

#[test]
fn character_only_when_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let dd = dir.path();
    let character = Settings { name: "Мира".into(), personality: "дерзкая, но заботливая".into(), speech: "коротко, с шутками".into(), ..Default::default() };
    save(dd, &character).unwrap();
    assert_eq!(prompt_block(dd, ""), "", "выключен — ни персонажа, ни правила");
    assert_eq!(turn_block(dd, &[]), None, "выключен — без блока в начале хода");
    save(dd, &Settings { enabled: true, ..character }).unwrap();
    put_outfit(dd, "summer");
    put_outfit(dd, "night");
    let on = prompt_block(dd, "");
    assert!(on.contains("name: Мира") && on.contains("personality: дерзкая, но заботливая") && on.contains("manner of speech: коротко"), "{on}");
    assert!(on.contains("[affection:+N]") && on.contains("[outfit:NAME] (NAME: night, summer)") && on.contains("update_state, section owner"), "{on}");
    assert_eq!(character_line(&Settings::default()), "", "персонаж не задан — строки нет");
}

#[test]
fn thresholds_unlock_motions() {
    // Границы порогов: на уровне ниже — закрыто, на пороге — открыто.
    for (name, level) in affection::MOTION_LEVELS {
        assert!(affection::unlocked(name, level), "{name} на {level}");
        if level > 0 {
            assert!(!affection::unlocked(name, level - 1), "{name} на {}", level - 1);
        }
    }
    assert!(!affection::unlocked("dance", 59) && affection::unlocked("dance", 60));
    assert!(!affection::unlocked("heart", 79) && affection::unlocked("heart", 80));
    assert!(affection::unlocked("nod", 0) && affection::unlocked("greeting", 0), "загруженные — сразу");
    for m in BUILTIN_MOTIONS {
        assert!(affection::MOTION_LEVELS.iter().any(|(n, _)| *n == m), "у встроенного {m} есть порог");
    }
    assert_eq!(affection::tier(0).0, "cold");
    assert_eq!(affection::tier(59).0, "friends");
    assert_eq!(affection::tier(60).0, "close");
    assert_eq!(affection::tier(100).0, "adores");
}

#[test]
fn step_is_limited_and_level_clamped() {
    let mut a = affection::Affection::default();
    assert_eq!(a.level, affection::START);
    assert_eq!(a.apply_tags(&[50], at(1)), affection::MAX_STEP, "+50 — не больше шага");
    assert_eq!(a.apply_tags(&[3, 4], at(1)), affection::MAX_STEP, "сумма тегов ответа тоже ограничена");
    assert_eq!(a.apply_tags(&[-999], at(1)), -affection::MAX_STEP);
    assert_eq!(a.apply_tags(&[2, -2], at(1)), 0);
    a.set(99, at(1));
    assert_eq!(a.apply_tags(&[5], at(1)), 1, "не выше 100");
    assert_eq!(a.level, 100);
    a.set(-10, at(1));
    assert_eq!(a.level, 0);
    assert_eq!(a.apply_tags(&[-5], at(1)), 0, "не ниже 0");
}

#[test]
fn silence_decays_affection() {
    let mut a = affection::Affection { level: 50, ..Default::default() };
    assert_eq!(a.decay(at(20)), 0, "владелец ещё не писал — не падает");
    a.owner_spoke(at(1));
    assert_eq!(a.decay(at(2)), 0, "день молчания — терпит");
    assert_eq!(a.decay(at(3)), 0, "два дня — ещё терпит");
    assert_eq!(a.decay(at(4)), -affection::DECAY_PER_DAY, "третий день — минус");
    assert_eq!(a.decay(at(4) + Days::hours(5)), 0, "те же сутки второй раз не считаются");
    assert_eq!(a.decay(at(6)), -2 * affection::DECAY_PER_DAY);
    assert_eq!(a.level, 50 - 3 * affection::DECAY_PER_DAY);
    a.owner_spoke(at(6));
    assert_eq!(a.decay(at(7)), 0, "заговорил — отсчёт заново");
}

#[test]
fn touches_grow_affection_with_limit() {
    let mut a = affection::Affection::default();
    let t0 = at(1);
    // Спам: 50 касаний за минуту — одно засчитано.
    let spam: i32 = (0..50).map(|i| a.touch(true, t0 + Days::seconds(i))).sum();
    assert_eq!(spam, 1, "спам касаниями не накручивает");
    // Раз в 2 минуты до конца окна — всего не больше лимита за окно.
    let n = (affection::TOUCH_WINDOW.num_minutes() / 2) as i32;
    let rest: i32 = (1..n).map(|i| a.touch(true, t0 + Days::minutes(2 * i as i64))).sum();
    assert_eq!(spam + rest, affection::TOUCH_CAP, "за окно — не больше {}", affection::TOUCH_CAP);
    // Сутки спама раз в секунду — не больше лимита на каждое окно.
    let mut c = affection::Affection::default();
    let day: i32 = (0..86_400).map(|i| c.touch(true, t0 + Days::seconds(i))).sum();
    assert!(day <= affection::TOUCH_CAP * 4, "сутки спама: {day}");
    // Новое окно — снова растёт.
    let mut b = affection::Affection::default();
    let up: i32 = (0..10).map(|i| b.touch(true, t0 + Days::minutes(3 * i))).sum();
    assert_eq!(up, affection::TOUCH_CAP);
    assert_eq!(b.touch(true, t0 + affection::TOUCH_WINDOW + Days::minutes(1)), 1, "после окна — снова +1");
    // Неуместное касание отнимает, тоже с лимитом и отдельно от приятных.
    assert_eq!(b.touch(false, t0 + affection::TOUCH_WINDOW + Days::minutes(1)), -1);
    let down: i32 = (2..40).map(|i| b.touch(false, t0 + affection::TOUCH_WINDOW + Days::minutes(3 * i))).sum();
    assert_eq!(down, 1 - affection::TOUCH_CAP);
    assert_eq!(b.history.last().map(|c| c.why.as_str()), Some("touch"));
    // Часы назад (переведены) — окно не ломается и не даёт лишнего.
    assert_eq!(b.touch(true, t0), 0, "касание из прошлого не засчитано");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_route_changes_affection_only_when_on() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let app = routes().with_state(e.desk.clone());
    let touch = |zone: &str| Request::post("/api/companion/touch").body(Body::from(json!({ "zone": zone, "gesture": "stroke" }).to_string())).unwrap();
    let (st, v) = call(&app, touch("head")).await;
    assert_eq!((st, v["delta"].clone(), v["level"].clone()), (200, json!(0), json!(affection::START)), "выключен — не меняет");
    let (st, _) = call(&app, touch("knee")).await;
    assert_eq!(st, 400, "неизвестная зона");
    put_outfit(&e.desk.paths.data_dir, "summer");
    let (st, _) = call(&app, Request::post("/api/companion").body(Body::from(r#"{"enabled":true}"#)).unwrap()).await;
    assert_eq!(st, 200);
    let (_, v) = call(&app, touch("head")).await;
    assert_eq!((v["delta"].clone(), v["level"].clone()), (json!(1), json!(affection::START + 1)));
    for _ in 0..20 {
        let (_, v) = call(&app, touch("face")).await;
        assert_eq!(v["delta"], json!(0), "спам сразу после — не засчитан");
    }
    let (_, v) = call(&app, touch("private")).await;
    assert_eq!((v["delta"].clone(), v["level"].clone()), (json!(-1), json!(affection::START)), "неуместная зона — минус");
    assert_eq!(view(&e.desk.paths.data_dir)["affection"]["level"], json!(affection::START), "записано на диск");
    // Новые зоны и прежняя `body` (старый веб) принимаются.
    for zone in ["lips", "nape", "back", "lowerBack", "butt", "chest", "belly", "neck", "hand", "thigh", "leg", "body"] {
        let (st, _) = call(&app, touch(zone)).await;
        assert_eq!(st, 200, "{zone}");
    }
}

#[test]
fn touch_zones_rude_and_aliases() {
    assert_eq!(affection::TOUCH_ZONES.len(), 16);
    assert!(touch_line::touch_text("lips", "stroke", "pleasant", 70, "").contains("lips"));
    assert!(!affection::rude_touch("lips", 0), "губы — не неуместно, реакция по симпатии");
    assert_eq!(affection::touch_zone("body"), Some("belly"), "прежняя зона корпуса — живот");
    assert_eq!(affection::touch_zone("lowerBack"), Some("lowerBack"));
    assert_eq!(affection::touch_zone("knee"), None);
    for z in ["chest", "butt", "private"] {
        assert!(affection::rude_touch(z, 5) && affection::rude_touch(z, 99), "{z} — неуместно до полной симпатии");
        assert!(!affection::rude_touch(z, affection::MAX), "{z} — на 100 можно всё");
    }
    let mut full = affection::Affection { level: affection::MAX, ..Default::default() };
    let t = Utc::now();
    assert_eq!(full.touch(!affection::rude_touch("private", full.level), t), 0);
    assert_eq!(full.level, affection::MAX, "на 100 касание не снижает симпатию");
    assert!(affection::rude_touch("thigh", touch_line::WARM - 1) && !affection::rude_touch("thigh", touch_line::WARM), "бедро — можно близким");
    for z in ["head", "face", "neck", "nape", "shoulder", "back", "arm", "hand", "belly", "lowerBack", "leg"] {
        assert!(!affection::rude_touch(z, 0), "{z}");
    }
    assert_eq!(touch_line::line_key("butt", "stroke", "rude"), "butt");
    assert_eq!(touch_line::line_key("thigh", "tap", "pleasant"), "thigh");
    assert_eq!(touch_line::line_key("lowerBack", "stroke", "pleasant"), "lowerBack.stroke");
    assert_eq!(touch_line::line_key("body", "tap", "pleasant"), "belly.tap");
    let t = touch_line::touch_text("back", "stroke", "pleasant", 60, "");
    assert!(t.contains("shoulder blades") && t.contains("from behind"), "{t}");
    assert!(touch_line::touch_text("chest", "tap", "rude", 10, "").contains("chest"));
    assert!(touch_line::touch_text("belly", "tap", "pleasant", 10, "").contains("belly"));
    assert!(touch_line::touch_text("body", "tap", "pleasant", 10, "").contains("belly"), "старая зона описана как живот");

    // Сохранённые фразы прежней зоны `body` читаются как `belly`, неизвестные ключи не мешают.
    let tmp = tempfile::tempdir().unwrap();
    let dd = tmp.path();
    let line = |key: &str, text: &str| touch_line::Saved { key: key.into(), warm: false, voice: "v".into(), text: text.into(), emotion: None };
    touch_line::remember(dd, line("body.tap", "Ай, живот!")).unwrap();
    touch_line::remember(dd, line("tail.stroke", "Мрр, хвостик")).unwrap();
    let keys: Vec<String> = touch_line::load_saved(dd).into_iter().map(|x| x.key).collect();
    assert_eq!(keys, vec!["belly.tap".to_string(), "tail.stroke".to_string()]);
}

#[test]
fn reply_tags_parsed_outside_code() {
    let t = reply::parse("[happy][affection:+3] Спасибо!\nТекст\n- [outfit:sakura] переоделась\nКонец абзаца [bg:night]\n```\n[affection:+5]\n```\nв середине [affection:+4] не тег");
    assert_eq!(t.affection, vec![3]);
    assert_eq!(t.outfit.as_deref(), Some("sakura"));
    assert_eq!(t.background.as_deref(), Some("night"));
    let tail = reply::parse("Ты сегодня молодец. [affection:+2]\n[AFFECTION:-1]");
    assert_eq!(tail.affection, vec![2, -1], "в конце строки и регистр — тоже");
    assert!(reply::parse("Обычный ответ [link](x)").is_empty());
    let said = reply::parse("[say: Мур, хозяин!][affection:+2] Итог задачи\n[happy] Готово [say: Ещё хочу] [bg:night]");
    assert_eq!(said.affection, vec![2], "реплика аватара в цепочке тегов не мешает");
    assert_eq!(said.background.as_deref(), Some("night"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curator_reply_tags_change_affection_outfit_and_background() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600 } }));
    let d = &e.desk;
    let dd = d.paths.data_dir.clone();
    let s = session::ensure_curator(d, "mega", None).await.unwrap();
    settle().await;
    // Выключен — теги ничего не меняют.
    e.fake.finish_turn(&s.id, "[outfit:sakura] Привет [affection:+5]");
    settle().await;
    assert_eq!((load(&dd).outfit, affection::load(&dd, Utc::now()).level), (None, affection::START));

    save(&dd, &Settings { enabled: true, ..Default::default() }).unwrap();
    put_outfit(&dd, "casual");
    put_outfit(&dd, "sakura");
    let mut rx = d.bus.subscribe();
    e.fake.finish_turn(&s.id, "[happy][outfit:sakura] Переоделась!\n[motion:dance][bg:night] Смотри. [affection:+9]");
    settle().await;
    let st = load(&dd);
    assert_eq!((st.outfit.as_deref(), st.background.as_deref()), (Some("sakura"), Some("night")));
    assert_eq!(affection::load(&dd, Utc::now()).level, affection::START + affection::MAX_STEP, "шаг ограничен");
    let mut changed = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, DeskEvent::CompanionChanged) {
            changed += 1;
        }
    }
    assert!(changed >= 2, "панель узнаёт о смене наряда и симпатии: {changed}");
    // Неизвестный наряд — мимо.
    e.fake.finish_turn(&s.id, "[outfit:nope] ой");
    settle().await;
    assert_eq!(load(&dd).outfit.as_deref(), Some("sakura"));

    // Блок в начале хода: уровень, закрытые движения; в ленте не виден.
    let (to, m) = session::owner_message(d, &d.claude().session(&s.id).unwrap(), OutgoingMessage { display_text: "станцуй".into(), with_context: false, prompt: "станцуй".into(), images: vec![], attachments: vec![] }).await;
    assert_eq!(to, s.id);
    assert!(m.prompt.contains(TURN_OPEN) && m.prompt.contains("Affection 35/100") && m.prompt.contains("dance (60)") && m.prompt.contains("Outfit: sakura"), "{}", m.prompt);
    assert_eq!(desk_claude::injected::strip(&m.prompt), "станцуй");
}

#[tokio::test]
async fn wardrobe_routes() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let app = routes().with_state(e.desk.clone());
    let (_, v) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!((v["outfit"].clone(), v["outfits"].clone()), (Value::Null, json!([])), "встроенных нарядов нет");
    assert_eq!(v["affection"]["level"], json!(affection::START));
    assert_eq!(v["motionLevels"]["dance"], json!(60));

    let post = |body: Value| Request::post("/api/companion").body(Body::from(body.to_string())).unwrap();
    let (st, v) = call(&app, post(json!({ "name": "  Мира ", "personality": "весёлая", "speech": "на ты" }))).await;
    assert_eq!((st, v["character"].clone()), (200, json!({ "name": "Мира", "personality": "весёлая", "speech": "на ты" })));
    let (st, _) = call(&app, post(json!({ "name": "x".repeat(MAX_NAME + 1) }))).await;
    assert_eq!(st, 400);
    let (st, _) = call(&app, post(json!({ "outfit": "nope" }))).await;
    assert_eq!(st, 400, "нет такого наряда");
    let (st, v) = call(&app, post(json!({ "background": "sunset", "affection": 72 }))).await;
    assert_eq!((st, v["background"].clone(), v["affection"]["level"].clone(), v["affection"]["tier"].clone()), (200, json!("sunset"), json!(72), json!("close")));

    // Свои наряды: только glTF, имя не `custom`; первый загруженный сразу действует.
    let (st, _) = call(&app, Request::put("/api/companion/outfits/custom").body(Body::from(glb(64))).unwrap()).await;
    assert_eq!(st, 400, "имя custom занято своей моделью");
    let (st, _) = call(&app, Request::put("/api/companion/outfits/Summer.vrm").body(Body::from(b"zip".to_vec())).unwrap()).await;
    assert_eq!(st, 400);
    let (st, v) = call(&app, Request::put("/api/companion/outfits/Summer.vrm").body(Body::from(glb(96))).unwrap()).await;
    assert_eq!((st, v["outfits"].clone(), v["outfit"].clone(), v["hasModel"].clone()), (200, json!([{ "name": "summer", "kind": "uploaded", "size": 96 }]), json!("summer"), json!(true)));
    let (st, v) = call(&app, Request::put("/api/companion/outfits/night").body(Body::from(glb(80))).unwrap()).await;
    assert_eq!((st, v["outfit"].clone()), (200, json!("night")), "имя встроенного фона наряду не мешает; по алфавиту первый");
    let (st, v) = call(&app, post(json!({ "outfit": "summer", "enabled": true }))).await;
    assert_eq!((st, v["outfit"].clone(), v["enabled"].clone()), (200, json!("summer"), json!(true)));
    let res = app.clone().oneshot(Request::get("/api/companion/outfits/summer").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let (_, v) = call(&app, Request::delete("/api/companion/outfits/summer").body(Body::empty()).unwrap()).await;
    assert_eq!((v["outfit"].clone(), v["enabled"].clone()), (json!("night"), json!(true)), "удалённый наряд — первый доступный");
    assert_eq!(load(&e.desk.paths.data_dir).outfit, None, "выбор пропавшего наряда сброшен");

    // Свои фоны: картинки по сигнатуре.
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0u8; 32]].concat();
    let (st, _) = call(&app, Request::put("/api/companion/backgrounds/room").body(Body::from(glb(64))).unwrap()).await;
    assert_eq!(st, 400, "не картинка");
    let (st, v) = call(&app, Request::put("/api/companion/backgrounds/Room.png").body(Body::from(png.clone())).unwrap()).await;
    assert_eq!((st, v["backgrounds"].as_array().unwrap().last().unwrap()["name"].clone()), (200, json!("room")));
    let res = app.clone().oneshot(Request::get("/api/companion/backgrounds/room").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers()["content-type"], "image/png");
    let (_, v) = call(&app, post(json!({ "background": "room" }))).await;
    assert_eq!(v["background"], "room");
    let (_, v) = call(&app, Request::delete("/api/companion/backgrounds/room").body(Body::empty()).unwrap()).await;
    assert_eq!(v["background"], "default");

    // Своя модель — наряд custom и выбирается сама.
    let (_, v) = call(&app, Request::put("/api/companion/model?name=me.vrm").body(Body::from(glb(128))).unwrap()).await;
    assert_eq!(v["outfit"], "custom");
    assert!(v["outfits"].as_array().unwrap().iter().any(|o| o["name"] == "custom" && o["label"] == "me.vrm"));
    let (_, v) = call(&app, Request::delete("/api/companion/model").body(Body::empty()).unwrap()).await;
    assert_eq!((v["outfit"].clone(), v["enabled"].clone()), (json!("night"), json!(true)), "наряд остался — компаньон включён");
    let (_, v) = call(&app, Request::delete("/api/companion/outfits/night").body(Body::empty()).unwrap()).await;
    assert_eq!((v["outfit"].clone(), v["enabled"].clone(), v["hasModel"].clone()), (Value::Null, json!(false), json!(false)), "последняя модель — выключен");
}

#[tokio::test]
async fn no_model_means_off_and_missing_outfit_falls_back() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let dd = e.desk.paths.data_dir.clone();
    let app = routes().with_state(e.desk.clone());
    // settings.json включён и указывает на наряд, которого нет, моделей нет вовсе.
    save(&dd, &Settings { enabled: true, outfit: Some("gone".into()), name: "Мира".into(), ..Default::default() }).unwrap();
    let (_, v) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!((v["enabled"].clone(), v["hasModel"].clone(), v["outfit"].clone()), (json!(false), json!(false), Value::Null));
    assert!(!enabled(&dd));
    assert_eq!(prompt_block(&dd, ""), "", "ни правила тегов, ни персонажа");
    assert_eq!(turn_block(&dd, &[]), None);

    // Появился наряд — он и действует вместо пропавшего.
    put_outfit(&dd, "x");
    let (_, v) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!((v["enabled"].clone(), v["hasModel"].clone(), v["outfit"].clone()), (json!(true), json!(true), json!("x")));
    assert!(prompt_block(&dd, "").contains("[outfit:NAME] (NAME: x)"));
    assert!(turn_block(&dd, &[]).unwrap().contains("Outfit: x (have: x)"));
}

/// Поддельный CLIProxy для живой реплики: отвечает `answer`, запоминает тела запросов.
async fn fake_line_proxy(answer: &'static str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    use axum::routing::post;
    let seen: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let seen = s2.clone();
            async move {
                seen.lock().unwrap().push(body);
                Json(json!({ "choices": [{ "message": { "role": "assistant", "content": answer } }] }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

#[tokio::test]
async fn initiative_settings_default_on_and_patch_validated() {
    assert!(initiative::Initiative::default().enabled && !initiative::Initiative::default().live, "инициатива включена, живые реплики выключены");
    assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("initiative"), "по умолчанию в файл не пишется");
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let app = routes().with_state(e.desk.clone());
    let (_, v) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!((v["initiative"]["enabled"].clone(), v["initiative"]["live"].clone(), v["initiative"]["gapMinutes"].clone()), (json!(true), json!(false), json!(20.0)));
    let post = |b: &'static str| Request::post("/api/companion").body(Body::from(b)).unwrap();
    let (st, v) = call(&app, post(r#"{"initiative":{"gapMinutes":0.1,"silenceMinutes":0.2,"live":true,"nightFrom":22}}"#)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["initiative"]["gapMinutes"].clone(), v["initiative"]["silenceMinutes"].clone(), v["initiative"]["live"].clone(), v["initiative"]["nightFrom"].clone(), v["initiative"]["workMinutes"].clone()), (json!(0.1), json!(0.2), json!(true), json!(22), json!(25.0)), "остальное не тронуто");
    for bad in [r#"{"initiative":{"gapMinutes":0}}"#, r#"{"initiative":{"nightTo":24}}"#, r#"{"initiative":{"awayMinutes":100000}}"#] {
        let (st, _) = call(&app, post(bad)).await;
        assert_eq!(st, 400, "{bad}");
    }
    assert_eq!(load(&e.desk.paths.data_dir).initiative.gap_minutes, 0.1, "ошибка ничего не меняет");
    let (_, v) = call(&app, post(r#"{"initiative":{"enabled":false}}"#)).await;
    assert_eq!(v["initiative"]["enabled"], json!(false));
}

#[test]
fn live_line_cleaned() {
    assert_eq!(initiative::clean_line("[happy] «Мур, ты тут?» [motion:wave]"), Some(("Мур, ты тут?".into(), Some("happy".into()))));
    assert_eq!(initiative::clean_line("  «Привет,\n  как дела?»  "), Some(("Привет, как дела?".into(), None)));
    assert_eq!(initiative::clean_line(" [sad] "), None);
    let long = "а".repeat(500);
    assert_eq!(initiative::clean_line(&long).unwrap().0.chars().count(), 201);
}

#[test]
fn cut_answer_trimmed_to_sentence_end() {
    assert_eq!(initiative::finish_cut("[happy] Мур, хозяин! Ещё чуть-чу").as_deref(), Some("[happy] Мур, хозяин!"));
    assert_eq!(initiative::finish_cut("Ой… а я уже ду").as_deref(), None, "до конца предложения — не фраза");
    assert_eq!(initiative::finish_cut("Мурр, хозяин, гладь ещё, у меня ушки дро"), None);
    assert_eq!(initiative::finish_cut("Мурр, так приятно. Ещё?").as_deref(), Some("Мурр, так приятно. Ещё?"));
}

/// Ответ, оборванный по `max_tokens`: обрубок без конца предложения не звучит и не копится, а
/// фраза до последнего конца предложения — да.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_line_never_says_or_saves_cut_words() {
    use axum::routing::post;
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["cut-a", "cut-b"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let fake = Router::new().route(
        "/v1/chat/completions",
        post(|Json(b): Json<Value>| async move {
            let text = if b["model"] == "cut-a" { "Мурр, хозяин, гладь ещё, у меня ушки дро" } else { "[happy] Мур, хозяин! Ещё чуть-чу" };
            Json(json!({ "choices": [{ "message": { "role": "assistant", "content": text }, "finish_reason": "length" }] }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, initiative: initiative::Initiative { live: true, ..Default::default() }, ..Default::default() }).unwrap();
    let app = routes().with_state(e.desk.clone());
    let (st, v) = call(&app, Request::post("/api/companion/touch/line").body(Body::from(r#"{"zone":"head","gesture":"stroke"}"#)).unwrap()).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["text"].as_str(), v["emotion"].as_str(), v["model"].as_str()), (Some("Мур, хозяин!"), Some("happy"), Some("cut-b")));
    let saved: Vec<String> = touch_line::load_saved(&dd).into_iter().map(|x| x.text).collect();
    assert_eq!(saved, ["Мур, хозяин!"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_line_uses_style_and_character_and_only_when_on() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let store = json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo }, "communicationStyle": { "curator": "игриво, с шутками" } }] });
    std::fs::write(dd.join("projects.json"), store.to_string()).unwrap();
    let (url, seen) = fake_line_proxy("[happy] «Задача влита — отлично!»").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    let app = routes().with_state(e.desk.clone());
    let line = || Request::post("/api/companion/line").body(Body::from(r##"{"project":"mega","occasion":"done","detail":"#12 Сборка"}"##)).unwrap();

    let (st, _) = call(&app, line()).await;
    assert_eq!(st, 409, "компаньон выключен");
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, name: "Мира".into(), speech: "коротко".into(), ..Default::default() }).unwrap();
    let (st, v) = call(&app, line()).await;
    assert_eq!(st, 409, "живые реплики по умолчанию выключены: {v}");
    assert!(seen.lock().unwrap().is_empty(), "выключено — ни одного запроса к модели");

    let (st, _) = call(&app, Request::post("/api/companion").body(Body::from(r#"{"initiative":{"live":true}}"#)).unwrap()).await;
    assert_eq!(st, 200);
    let (st, v) = call(&app, Request::post("/api/companion/line").body(Body::from(r#"{"project":"mega","occasion":"nope"}"#)).unwrap()).await;
    assert_eq!(st, 400, "{v}");
    let (st, v) = call(&app, line()).await;
    assert_eq!((st, v["text"].clone(), v["emotion"].clone()), (200, json!("Задача влита — отлично!"), json!("happy")), "{v}");
    let body = seen.lock().unwrap()[0].clone();
    assert_eq!(body["model"], "mini");
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("Avatar voice style (set by the owner): игриво, с шутками") && system.contains("name: Мира") && system.contains("manner of speech: коротко"), "{system}");
    assert!(body["messages"][1]["content"].as_str().unwrap().contains("#12 Сборка"));

    let (st, _) = call(&app, Request::post("/api/companion").body(Body::from(r#"{"initiative":{"enabled":false}}"#)).unwrap()).await;
    assert_eq!(st, 200);
    let (st, _) = call(&app, line()).await;
    assert_eq!(st, 409, "инициатива выключена — живых реплик нет");
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(e.fake.created.lock().unwrap().is_empty() && e.fake.sent.lock().unwrap().is_empty(), "куратор не будится: ни сессий, ни сообщений");
}

#[test]
fn touch_line_prompt_has_touch_and_recent_chat() {
    let t = touch_line::touch_text("head", "stroke", "pleasant", 55, "relaxed");
    assert!(t.contains("is stroking") && t.contains("top of your head") && t.contains("55 of 100") && t.contains("relaxed"), "{t}");
    let t = touch_line::touch_text("private", "tap", "rude", 10, "");
    assert!(t.contains("poked") && t.contains("inappropriate") && t.contains("too forward"), "{t}");
    assert!(touch_line::touch_text("face", "tap", "enough", 40, "").contains("over and over"));
    let line = |role: &str, text: &str| chat::Line { role: role.into(), text: text.into(), ts: String::new(), model: String::new() };
    let mut hist: Vec<chat::Line> = (0..10).map(|i| line(if i % 2 == 0 { "owner" } else { "avatar" }, &format!("реплика {i}"))).collect();
    hist.push(line("owner", &"д".repeat(500)));
    let u = touch_line::user_prompt("TOUCH", &hist);
    assert!(u.starts_with("TOUCH") && u.contains("Recent conversation"), "{u}");
    assert!(!u.contains("реплика 4") && u.contains("You: реплика 9") && u.contains("Owner: реплика 6"), "только последние {}: {u}", touch_line::HISTORY);
    assert!(!u.contains(&"д".repeat(201)), "длинные реплики обрезаны");
    assert_eq!(touch_line::user_prompt("TOUCH", &[]), "TOUCH", "без истории — только касание");
    let s = Settings { name: "Мира".into(), ..Default::default() };
    let sys = touch_line::system_prompt(&s, "игриво");
    assert!(sys.contains("touched you") && sys.contains("name: Мира") && sys.contains("Avatar voice style (set by the owner): игриво"), "{sys}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_line_uses_chat_model_and_history_only_when_live() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let store = json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo }, "communicationStyle": { "curator": "игриво, с шутками" } }] });
    std::fs::write(dd.join("projects.json"), store.to_string()).unwrap();
    let (url, seen) = fake_line_proxy("[relaxed] «Мрр, ещё!»").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    let app = routes().with_state(e.desk.clone());
    let touch = |b: Value| Request::post("/api/companion/touch/line").body(Body::from(b.to_string())).unwrap();
    let ok = || touch(json!({ "project": "mega", "zone": "head", "gesture": "stroke", "kind": "pleasant", "emotion": "relaxed" }));

    let (st, _) = call(&app, ok()).await;
    assert_eq!(st, 409, "компаньон выключен");
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, name: "Мира".into(), ..Default::default() }).unwrap();
    let (st, v) = call(&app, ok()).await;
    assert_eq!(st, 409, "живые реплики выключены: {v}");
    assert!(seen.lock().unwrap().is_empty(), "выключено — ни одного запроса к модели");

    let (st, _) = call(&app, Request::post("/api/companion").body(Body::from(r#"{"initiative":{"live":true}}"#)).unwrap()).await;
    assert_eq!(st, 200);
    let (st, _) = call(&app, touch(json!({ "zone": "knee", "gesture": "tap" }))).await;
    assert_eq!(st, 400, "нет такой зоны");
    let (st, _) = call(&app, touch(json!({ "zone": "head", "gesture": "kick" }))).await;
    assert_eq!(st, 400, "нет такого жеста");
    assert!(seen.lock().unwrap().is_empty());

    // Разговор в мини-чате — модель касания его видит.
    let (st, _) = call(&app, Request::post("/api/companion/chat").body(Body::from(json!({ "text": "я сегодня устал", "project": "mega" }).to_string())).unwrap()).await;
    assert_eq!(st, 200);
    let (st, v) = call(&app, ok()).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["text"].clone(), v["emotion"].clone(), v["model"].clone()), (json!("Мрр, ещё!"), json!("relaxed"), json!("mini")));
    let body = seen.lock().unwrap().last().unwrap().clone();
    assert_eq!(body["model"], "mini", "та же модель, что у мини-чата");
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("touched you") && system.contains("name: Мира") && system.contains("игриво, с шутками"), "{system}");
    let user = body["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("is stroking") && user.contains("top of your head") && user.contains("Owner: я сегодня устал"), "{user}");
    assert_eq!(chat::load(&dd).len(), 2, "реплика на касание в историю мини-чата не пишется");

    // Выбранная владельцем модель мини-чата — первой.
    let (st, _) = call(&app, Request::post("/api/companion").body(Body::from(r#"{"chatModel":"qwen3-30b-a3b"}"#)).unwrap()).await;
    assert_eq!(st, 200);
    let (_, v) = call(&app, ok()).await;
    assert_eq!(v["model"], "qwen3-30b-a3b", "{v}");
    assert!(e.fake.created.lock().unwrap().is_empty() && e.fake.sent.lock().unwrap().is_empty(), "куратор не будится");

    // Удачные фразы копятся без дублей и отдаются для нынешних персонажа и стиля.
    let lines = || Request::get("/api/companion/touch/lines?project=mega").body(Body::empty()).unwrap();
    let (st, v) = call(&app, lines()).await;
    assert_eq!(st, 200);
    let got = v["lines"].as_array().unwrap();
    assert_eq!(got.len(), 1, "одна и та же фраза — один раз: {v}");
    assert_eq!((got[0]["key"].clone(), got[0]["text"].clone(), got[0]["emotion"].clone()), (json!("head.stroke"), json!("Мрр, ещё!"), json!("relaxed")));
    save(&dd, &Settings { enabled: true, name: "Лана".into(), ..Default::default() }).unwrap();
    let (_, v) = call(&app, lines()).await;
    assert_eq!(v["lines"], json!([]), "другой персонаж — старые фразы не к месту");
    assert_eq!(touch_line::load_saved(&dd).len(), 1, "но из файла не пропали");
}

#[test]
fn touch_lines_saved_per_slot_without_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let dd = tmp.path();
    let line = |key: &str, text: String| touch_line::Saved { key: key.into(), warm: true, voice: "v".into(), text, emotion: None };
    assert_eq!(touch_line::line_key("head", "tap", "pleasant"), "head.tap");
    assert_eq!(touch_line::line_key("private", "stroke", "rude"), "private");
    assert_eq!(touch_line::line_key("face", "tap", "enough"), "enough");
    for i in 0..touch_line::KEEP_PER_SLOT + 5 {
        touch_line::remember(dd, line("head.tap", format!("фраза {i}"))).unwrap();
    }
    touch_line::remember(dd, line("head.tap", "фраза 34".into())).unwrap();
    touch_line::remember(dd, line("face.tap", "другая".into())).unwrap();
    let all = touch_line::load_saved(dd);
    let head: Vec<&str> = all.iter().filter(|x| x.key == "head.tap").map(|x| x.text.as_str()).collect();
    assert_eq!(head.len(), touch_line::KEEP_PER_SLOT, "на место — не больше KEEP_PER_SLOT");
    assert_eq!(head[0], "фраза 5", "вытесняются самые старые");
    assert_eq!(head.iter().filter(|t| **t == "фраза 34").count(), 1, "без дублей");
    assert!(all.iter().any(|x| x.key == "face.tap"), "чужое место не трогается");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_line_gives_up_before_web_timeout() {
    use axum::routing::post;
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["slow-a", "slow-b"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let slow = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            Json(json!({ "choices": [{ "message": { "role": "assistant", "content": "поздно" } }] }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, slow).await.unwrap() });
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, initiative: initiative::Initiative { live: true, ..Default::default() }, ..Default::default() }).unwrap();
    let app = routes().with_state(e.desk.clone());
    let started = std::time::Instant::now();
    let (st, v) = call(&app, Request::post("/api/companion/touch/line").body(Body::from(r#"{"zone":"arm","gesture":"tap"}"#)).unwrap()).await;
    assert_eq!(st, 503, "{v}");
    assert!(started.elapsed() < std::time::Duration::from_millis(3900), "ответ до таймаута веба (4 с): {:?}", started.elapsed());
}

/// Касание — фраза из запаса этого места, выбранная решателем (`crate::decide`), без повтора подряд;
/// запас пуст, решатель не уверен или «ни одна не подходит» — генерация, как раньше.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_line_picks_from_pool_or_generates() {
    use crate::decide::{self, fake::Fixed};
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let (url, seen) = fake_line_proxy("[happy] Сгенерировано!").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, initiative: initiative::Initiative { live: true, ..Default::default() }, ..Default::default() }).unwrap();
    let app = routes().with_state(e.desk.clone());
    let touch = |zone: &str| Request::post("/api/companion/touch/line").body(Body::from(json!({ "zone": zone, "gesture": "stroke", "emotion": "relaxed" }).to_string())).unwrap();
    let sure = std::sync::Arc::new(Fixed::new(Some(0), 0.9));
    decide::set_for_tests(&dd, sure.clone());

    // Запаса нет — решатель не спрашивается, фраза генерируется и ложится в запас.
    let (st, v) = call(&app, touch("head")).await;
    assert_eq!((st, v["text"].clone(), v["from"].clone()), (200, json!("Сгенерировано!"), json!("live")), "{v}");
    assert_eq!(sure.calls(), 0);
    let first = touch_line::load_saved(&dd)[0].clone();
    assert_eq!(first.key, "head.stroke");
    // Запас: три фразы этого места, по одной — другой теплоты, другого голоса и другого места.
    let line = |key: &str, warm: bool, voice: &str, text: &str, emo: Option<&str>| touch_line::Saved { key: key.into(), warm, voice: voice.into(), text: text.into(), emotion: emo.map(String::from) };
    for l in [
        line("head.stroke", first.warm, &first.voice, "Мрр, ещё!", Some("relaxed")),
        line("head.stroke", first.warm, &first.voice, "Ой, ушки!", None),
        line("head.stroke", !first.warm, &first.voice, "Не та теплота", None),
        line("head.stroke", first.warm, "другой", "Не тот голос", None),
        line("face.stroke", first.warm, &first.voice, "Не то место", None),
    ] {
        touch_line::remember(&dd, l).unwrap();
    }

    let before = seen.lock().unwrap().len();
    let mut said = Vec::new();
    for _ in 0..4 {
        let (st, v) = call(&app, touch("head")).await;
        assert_eq!((st, v["from"].clone(), v["model"].clone()), (200, json!("pool"), json!("fake")), "{v}");
        said.push(v["text"].as_str().unwrap().to_string());
    }
    assert_eq!(seen.lock().unwrap().len(), before, "из запаса — без генерации");
    // Только что сгенерированная «Сгенерировано!» недавно сказана — первой из запаса идёт «Мрр, ещё!»;
    // в запасе места три фразы — не предлагаются две последние сказанные.
    assert_eq!(said, ["Мрр, ещё!", "Ой, ушки!", "Сгенерировано!", "Мрр, ещё!"], "без повтора подряд");
    let q = sure.seen.lock().unwrap()[0].clone();
    assert_eq!(q.options, ["[relaxed] Мрр, ещё!", "Ой, ушки!"], "только это место, теплота и голос, без недавних");
    assert_eq!(q.goal, decide::Goal::AnyFits);
    assert!(q.context.contains("top of your head") && q.context.contains("is stroking") && q.context.contains("Your face already shows: relaxed") && q.context.contains("affection"), "{}", q.context);
    assert_eq!(sure.seen.lock().unwrap().last().unwrap().options, ["[relaxed] Мрр, ещё!"], "недавние не предлагаются");

    // Не уверен — генерация.
    decide::set_for_tests(&dd, std::sync::Arc::new(Fixed::new(Some(0), 0.3)));
    let (_, v) = call(&app, touch("head")).await;
    assert_eq!((v["text"].clone(), v["from"].clone()), (json!("Сгенерировано!"), json!("live")), "{v}");
    // «Ни одна не подходит» — генерация.
    let none = std::sync::Arc::new(Fixed::new(None, 0.95));
    decide::set_for_tests(&dd, none.clone());
    let (_, v) = call(&app, touch("head")).await;
    assert_eq!(v["from"], "live", "{v}");
    assert_eq!(none.calls(), 1);
    // Решатель сломан — генерация.
    decide::set_for_tests(&dd, std::sync::Arc::new(decide::fake::Broken));
    let (st, v) = call(&app, touch("head")).await;
    assert_eq!((st, v["from"].clone()), (200, json!("live")), "{v}");
    // Решатель вернул номер вне запаса — генерация, а не паника.
    decide::set_for_tests(&dd, std::sync::Arc::new(Fixed::new(Some(99), 0.99)));
    let (_, v) = call(&app, touch("head")).await;
    assert_eq!(v["from"], "live", "{v}");
}

/// Запас места пополняется по одной фразе, непохожей на прежние, до `REFILL_TARGET` — и не дальше;
/// фоновая генерация одна за раз и не чаще `REFILL_GAP`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn touch_pool_refills_up_to_target_only() {
    use axum::routing::post;
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let seen: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let s2 = seen.clone();
    let fake = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(b): Json<Value>| {
            let seen = s2.clone();
            async move {
                let n = {
                    let mut s = seen.lock().unwrap();
                    s.push(b);
                    s.len()
                };
                Json(json!({ "choices": [{ "message": { "role": "assistant", "content": format!("[happy] Фраза номер {n}.") } }] }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let target = crate::cliproxy::CliproxyTarget { base_url: url, token: "c".into(), keys_file: dd.join("keys.env") };
    let r = touch_line::Refill { key: "arm.tap".into(), warm: false, voice: "v".into(), system: "SYS".into(), touch: "TOUCH".into() };
    let models = vec!["mini".to_string()];
    let mut added = 0;
    for _ in 0..touch_line::REFILL_TARGET + 3 {
        if touch_line::refill_once(&e.desk, &target, &models, &r).await {
            added += 1;
        }
    }
    assert_eq!(added, touch_line::REFILL_TARGET);
    assert_eq!(seen.lock().unwrap().len(), touch_line::REFILL_TARGET, "запас полон — к модели не ходит");
    let saved = touch_line::load_saved(&dd);
    assert_eq!(saved.len(), touch_line::REFILL_TARGET);
    assert!(saved.iter().all(|x| x.key == "arm.tap" && !x.warm && x.voice == "v" && x.emotion.as_deref() == Some("happy")));
    let last = seen.lock().unwrap().last().unwrap().clone();
    assert_eq!(last["messages"][0]["content"], "SYS");
    let user = last["messages"][1]["content"].as_str().unwrap();
    assert!(user.starts_with("TOUCH") && user.contains("say something different") && user.contains("- Фраза номер 1."), "{user}");

    // Одна фоновая генерация за раз и пауза между ними.
    assert!(touch_line::refill_begin(&dd));
    assert!(!touch_line::refill_begin(&dd), "уже идёт");
    touch_line::refill_done(&dd);
    assert!(!touch_line::refill_begin(&dd), "с прошлой не прошло REFILL_GAP");
}

#[test]
fn touch_pool_candidates_skip_recent() {
    let tmp = tempfile::tempdir().unwrap();
    let dd = tmp.path();
    let line = |text: &str| touch_line::Saved { key: "head.tap".into(), warm: true, voice: "v".into(), text: text.into(), emotion: None };
    let saved: Vec<_> = ["a", "b", "c", "d", "e"].iter().map(|t| line(t)).collect();
    let slot = touch_line::slot_id("head.tap", true, "v");
    for t in ["a", "b", "c", "d"] {
        touch_line::said(dd, &slot, t);
    }
    touch_line::said(dd, &slot, "b");
    let recent = touch_line::recent(dd, &slot);
    assert_eq!(recent.len(), touch_line::RECENT);
    assert_eq!(recent.last().map(String::as_str), Some("b"), "повтор — в конец");
    let texts: Vec<String> = touch_line::candidates(&saved, "head.tap", true, "v", &recent).into_iter().map(|x| x.text).collect();
    assert!(!texts.contains(&"b".to_string()) && texts.contains(&"e".to_string()), "{texts:?}");
    assert!(touch_line::recent(dd, &touch_line::slot_id("head.tap", false, "v")).is_empty(), "другая теплота — своя память");
    // Мало фраз — не предлагаются только последние; единственная только что сказанная — не предлагается.
    let two = &saved[1..3];
    let texts: Vec<String> = touch_line::candidates(two, "head.tap", true, "v", &recent).into_iter().map(|x| x.text).collect();
    assert_eq!(texts, ["c"], "из b и c — не последняя сказанная");
    assert!(touch_line::candidates(&saved[1..2], "head.tap", true, "v", &recent).is_empty());
}

// ---------- память о хозяине (`owner.rs`) ----------
// Факты в тестах выдуманные: ни одного настоящего факта владельца.

fn day(m: u32, d: u32) -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

#[test]
fn owner_facts_parsed_dated_and_merged() {
    assert_eq!(owner::parse("- Зовут Тестер\n* любит чай  с лимоном\n\n• любит чай с лимоном\n"), vec!["Зовут Тестер", "любит чай с лимоном"], "маркеры, пробелы, повторы");
    assert_eq!(owner::merged("- а", "- б\n- а", true).unwrap(), "- а\n- б");
    assert_eq!(owner::merged("- а", "- б", false).unwrap(), "- б");
    let many: String = (0..=owner::MAX_FACTS).map(|i| format!("- факт {i}\n")).collect();
    assert!(owner::merged("", &many, false).is_err(), "больше предела — отказ, а не срез");
    let today = day(12, 4);
    assert_eq!(owner::date_of("20.12 — концерт в клубе", today), Some(day(12, 20)));
    assert_eq!(owner::date_of("день рождения кота 03.01", today), Some(chrono::NaiveDate::from_ymd_opt(2027, 1, 3).unwrap()), "без года — ближайшее повторение");
    assert_eq!(owner::date_of("собеседование 2026-11-30", today), Some(day(11, 30)));
    assert_eq!(owner::date_of("свадьба друга 7 декабря", today), Some(day(12, 7)));
    assert_eq!(owner::date_of("переезд 01.02.27", today), Some(chrono::NaiveDate::from_ymd_opt(2027, 2, 1).unwrap()));
    assert_eq!(owner::date_of("любит версию 3.14 больше 2.0", today), None, "не дата: месяц больше 12");
    assert_eq!(owner::date_of("любит кофе", today), None);
    assert!(owner::is_section("owner") && owner::is_section("О хозяине") && owner::is_section("о хоз") && !owner::is_section("facts"));
}

#[test]
fn owner_facts_in_turn_block_limited() {
    let today = day(12, 4);
    let facts: Vec<String> = vec!["Зовут Тестер".into(), "любит зелёный чай".into(), "05.12 — экзамен по вождению".into(), "02.12 — концерт в клубе".into(), "в марте 10.03 отпуск".into()]
        .into_iter()
        .chain((0..20).map(|i| format!("длинный факт номер {i}: {}", "очень подробно ".repeat(12))))
        .collect();
    let picked = owner::pick(&facts, today);
    assert_eq!(picked[0], "05.12 — экзамен по вождению (tomorrow)", "{picked:?}");
    assert_eq!(picked[1], "02.12 — концерт в клубе (2 days ago)");
    assert_eq!(picked[2], "Зовут Тестер", "потом первый факт (имя)");
    assert!(picked.len() <= owner::TURN_FACTS && picked.iter().map(|f| f.chars().count()).sum::<usize>() <= owner::TURN_CHARS, "{picked:?}");
    assert!(!picked.iter().any(|f| f.contains("отпуск")), "далёкая дата — не уместна сейчас: {picked:?}");
    let line = owner::turn_line(&facts, today).unwrap();
    assert!(line.chars().count() <= owner::TURN_CHARS + 120, "строка фактов с пределом длины: {}", line.chars().count());
    assert_eq!(owner::turn_line(&[], today), None);

    let dir = tempfile::tempdir().unwrap();
    let dd = dir.path();
    assert_eq!(turn_block(dd, &facts), None, "компаньон выключен — ни блока, ни фактов");
    save(dd, &Settings { enabled: true, ..Default::default() }).unwrap();
    put_outfit(dd, "x");
    let block = turn_block(dd, &facts).unwrap();
    assert!(block.contains("Owner facts") && block.contains("Зовут Тестер") && block.ends_with(TURN_CLOSE), "{block}");
    let plain = turn_block(dd, &[]).unwrap();
    assert!(!plain.contains("Owner facts"), "после очистки — без фактов: {plain}");
    assert!(block.chars().count() <= plain.chars().count() + owner::TURN_CHARS + 120, "блок не раздувается");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_memory_from_curator_notes_edited_and_forgotten() {
    use crate::board::memory::{self, Agent};
    use crate::board::{mcp, Caller, Role};
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    let d = &e.desk;
    let dd = d.paths.data_dir.clone();
    save(&dd, &Settings { enabled: true, ..Default::default() }).unwrap();
    put_outfit(&dd, "x");
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    mcp::call(d, &curator, "update_state", &json!({ "section": "facts", "content": "Репозиторий в /srv/demo" })).await.unwrap();
    let mut rx = d.bus.subscribe();
    mcp::call(d, &curator, "update_state", &json!({ "section": "owner", "content": "- Зовут Тестер\n- любит зелёный чай" })).await.unwrap();
    mcp::call(d, &curator, "update_state", &json!({ "section": "owner", "content": "- 20.12 — концерт в клубе", "mode": "append" })).await.unwrap();
    assert!(matches!(rx.try_recv(), Ok(crate::types::DeskEvent::CompanionChanged)), "экран памяти обновится сам");
    let task = Caller { project: "mega".into(), role: Role::Task("t1".into()), chat: None };
    assert!(mcp::call(d, &task, "update_state", &json!({ "section": "owner", "content": "x" })).await.is_err(), "раздел о хозяине — только у куратора");
    let state = d.board.memory.state("mega", &Agent::Curator);
    assert!(state.contains("## О хозяине\n- Зовут Тестер\n- любит зелёный чай\n- 20.12 — концерт в клубе") && state.contains("/srv/demo"), "{state}");
    let journal = crate::board::memory::parse(&state).into_iter().find(|(h, _)| h == crate::board::memory::JOURNAL).map(|(_, b)| b).unwrap_or_default();
    assert!(!journal.contains("Тестер") && !journal.contains("концерт"), "в журнал доски факты не пишутся: {journal}");

    // Блок [КОМПАНЬОН] в начале хода куратора — с фактами.
    let msg = |t: &str| crate::claude_api::OutgoingMessage { display_text: t.into(), with_context: false, prompt: t.into(), images: vec![], attachments: vec![] };
    let sent = memory::prepare_for(d, "mega", &Agent::Curator, msg("привет")).prompt;
    assert!(sent.contains(TURN_OPEN) && sent.contains("Зовут Тестер") && sent.ends_with("привет"), "{sent}");

    // Экран «Что я о тебе помню»: список, правка, удаление, «Забыть всё».
    let app = routes().with_state(d.clone());
    let (st, v) = call(&app, Request::get("/api/companion/memory").body(Body::empty()).unwrap()).await;
    assert_eq!((st, v["total"].clone()), (200, json!(3)), "{v}");
    let mega = v["projects"].as_array().unwrap().iter().find(|p| p["id"] == "mega").unwrap().clone();
    assert_eq!(mega["facts"][2]["text"], "20.12 — концерт в клубе");
    assert!(mega["facts"][2]["date"].as_str().unwrap().ends_with("-12-20"), "{mega}");
    let post = |b: Value| Request::post("/api/companion/memory").body(Body::from(b.to_string())).unwrap();
    let (st, v) = call(&app, post(json!({ "project": "mega", "index": 1, "old": "любит чёрный чай", "text": "x" }))).await;
    assert_eq!(st, 409, "устаревший список — отказ: {v}");
    let (st, _) = call(&app, post(json!({ "project": "mega", "index": 1, "old": "любит зелёный чай", "text": "любит улун" }))).await;
    assert_eq!(st, 200);
    let (st, _) = call(&app, post(json!({ "project": "mega", "index": 0, "old": "Зовут Тестер", "text": "" }))).await;
    assert_eq!(st, 200);
    let (st, v) = call(&app, post(json!({ "project": "mega", "text": "боится пауков" }))).await;
    assert_eq!(st, 200);
    let facts: Vec<String> = v["projects"].as_array().unwrap().iter().find(|p| p["id"] == "mega").unwrap()["facts"].as_array().unwrap().iter().map(|f| f["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(facts, ["любит улун", "20.12 — концерт в клубе", "боится пауков"]);
    assert_eq!(owner::facts(d, "mega"), facts, "правка — в записках куратора, второго хранилища нет");
    let (st, _) = call(&app, post(json!({ "project": "nope", "text": "x" }))).await;
    assert_eq!(st, 404);

    let (st, v) = call(&app, Request::delete("/api/companion/memory").body(Body::empty()).unwrap()).await;
    assert_eq!((st, v["total"].clone()), (200, json!(0)));
    let state = d.board.memory.state("mega", &Agent::Curator);
    assert!(!state.contains("О хозяине") && !state.contains("улун") && state.contains("/srv/demo"), "забыто только о хозяине: {state}");
    let sent = memory::prepare_for(d, "mega", &Agent::Curator, msg("ещё")).prompt;
    assert!(sent.contains(TURN_OPEN) && !sent.contains("Owner facts"), "после «Забыть всё» — без фактов: {sent}");
}

/// Сборки: `private_check.py` находит факт о хозяине из записок куратора в дереве сборки (текст в отчёт
/// не выводит) и не пускает в сборку сами записки. Папка данных и конфиг — временные, факты выдуманные.
#[test]
fn private_check_blocks_owner_facts_in_builds() {
    if std::process::Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 нет — пропуск");
        return;
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/private_check.py");
    let tmp = tempfile::tempdir().unwrap();
    let (data, xdg, tree) = (tmp.path().join("data"), tmp.path().join("xdg"), tmp.path().join("tree"));
    std::fs::create_dir_all(data.join("projects/demo")).unwrap();
    std::fs::create_dir_all(&xdg).unwrap();
    std::fs::create_dir_all(tree.join("src")).unwrap();
    let state = "# Состояние\n\n## О хозяине\n- 20.12 — концерт группы Выдумка\n- держит черепаху Шуршу\n";
    std::fs::write(data.join("projects/demo/curator-state.md"), state).unwrap();
    let run = || {
        let out = std::process::Command::new("python3").arg("-I").arg(&script).arg(&tree).arg(tmp.path()).env("DESK_DATA_DIR", &data).env("XDG_CONFIG_HOME", &xdg).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    std::fs::write(tree.join("src/a.ts"), "export const x = 1;\n").unwrap();
    assert_eq!(run().0, Some(0), "чистое дерево: {}", run().1);
    std::fs::write(tree.join("src/a.ts"), "// держит черепаху Шуршу\n").unwrap();
    let (code, out) = run();
    assert_eq!(code, Some(1), "факт в сборке: {out}");
    assert!(out.contains("факт о владельце") && !out.contains("Шуршу"), "текст факта в отчёт не попадает: {out}");
    std::fs::write(tree.join("src/a.ts"), "export const x = 1;\n").unwrap();
    std::fs::write(tree.join("curator-state.md"), "x").unwrap();
    let (code, out) = run();
    assert_eq!(code, Some(1), "записки в сборке: {out}");
}

// ---------- мини-чат с компаньоном (`chat.rs`) ----------

#[test]
fn mini_chat_reply_cleaned_and_context_trimmed() {
    assert_eq!(chat::clean_reply("  [happy] [say: Мур, хозяин!]\n\n  Как ты?  "), Some("[happy] Мур, хозяин!\nКак ты?".into()));
    assert_eq!(chat::clean_reply(" \n "), None);
    assert_eq!(chat::clean_reply(&"а".repeat(5000)).unwrap().chars().count(), 1201);
    // Наряд посреди фразы (так пишет модель мини-чата) — в начало строки, симпатия — в конец: иначе
    // наряд не применялся и тег был виден в тексте.
    let mid = "[motion:shy] Хозяин, кошечка уже на мне. [outfit:neko] Мурр, ну как тебе? [affection:+2] Ещё?";
    let clean = chat::clean_reply(mid).unwrap();
    assert_eq!(clean, "[motion:shy] [outfit:neko] Хозяин, кошечка уже на мне. Мурр, ну как тебе? Ещё? [affection:+2]");
    let edges = "[happy][motion:wave] Привет, хозяин! [affection:+2]";
    assert_eq!(chat::clean_reply(edges).as_deref(), Some(edges), "теги по краям не трогаем");
    let tags = reply::parse(&clean);
    assert_eq!((tags.outfit.as_deref(), tags.affection), (Some("neko"), vec![2]));
    assert_eq!(chat::clean_reply("Просто текст [не тег] тут"), Some("Просто текст [не тег] тут".into()));
    let cut = "[motion:dreamy] Хозяин, сначала бы я села к тебе на колени. Потом шептала бы, как хочу тебя всег";
    assert_eq!(chat::finish_reply(cut, true), "[motion:dreamy] Хозяин, сначала бы я села к тебе на колени.");
    assert_eq!(chat::finish_reply(cut, false), cut, "не оборван — как есть");
    assert_eq!(chat::finish_reply("Хозяин, хочу тебя всег", true), "Хозяин, хочу тебя всег…", "без конца предложения — с многоточием");
    let history: Vec<chat::Line> = (0..30).map(|i| chat::Line { role: if i % 2 == 0 { "owner" } else { "avatar" }.into(), text: format!("{i}"), ts: String::new(), model: String::new() }).collect();
    let m = chat::messages("sys", &history);
    assert_eq!(m.len(), 1 + chat::CONTEXT);
    assert_eq!((m[0]["role"].as_str(), m[1]["content"].as_str(), m[1]["role"].as_str()), (Some("system"), Some("10"), Some("user")));
    assert_eq!(m.last().unwrap()["role"], "assistant");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mini_chat_keeps_own_history_and_leaves_curator_alone() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let store = json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo }, "communicationStyle": { "curator": "игриво, с шутками" } }] });
    std::fs::write(dd.join("projects.json"), store.to_string()).unwrap();
    let (url, seen) = fake_line_proxy("[happy][motion:wave] Привет, хозяин! [affection:+2]").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    let app = routes().with_state(e.desk.clone());
    let send = |t: &str| Request::post("/api/companion/chat").body(Body::from(json!({ "text": t, "project": "mega" }).to_string())).unwrap();
    let get = || Request::get("/api/companion/chat").body(Body::empty()).unwrap();

    let (st, _) = call(&app, send("привет")).await;
    assert_eq!(st, 409, "компаньон выключен");
    assert!(seen.lock().unwrap().is_empty());
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, name: "Мира".into(), ..Default::default() }).unwrap();
    let (st, _) = call(&app, send("   ")).await;
    assert_eq!(st, 400, "пустое сообщение");

    let (st, v) = call(&app, send("привет")).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["reply"]["role"].as_str(), v["reply"]["text"].as_str()), (Some("avatar"), Some("[happy][motion:wave] Привет, хозяин! [affection:+2]")));
    let (st, v) = call(&app, send("как дела?")).await;
    assert_eq!(st, 200, "{v}");
    let body = seen.lock().unwrap()[1].clone();
    assert_eq!(body["model"], "mini");
    assert_eq!(v["reply"]["model"], "mini", "строка компаньона помнит модель");
    let msgs = body["messages"].as_array().unwrap();
    let roles: Vec<&str> = msgs.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"], "контекст — только мини-чат");
    assert_eq!(msgs[3]["content"], "как дела?");
    let system = msgs[0]["content"].as_str().unwrap();
    assert!(system.contains("name: Мира") && system.contains("игриво, с шутками") && system.contains("curator's work chat"), "{system}");

    let (_, v) = call(&app, get()).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 4);
    let (st, _) = call(&app, Request::delete("/api/companion/chat").body(Body::empty()).unwrap()).await;
    assert_eq!(st, 200);
    let (_, v) = call(&app, get()).await;
    assert!(v["items"].as_array().unwrap().is_empty(), "«Забыть разговор» очищает историю");

    let set = |m: &str| Request::post("/api/companion").body(Body::from(json!({ "chatModel": m }).to_string())).unwrap();
    let (st, v) = call(&app, set("qwen3-30b-a3b")).await;
    assert_eq!((st, v["chatModel"].as_str()), (200, Some("qwen3-30b-a3b")));
    let (st, _) = call(&app, set("две модели")).await;
    assert_eq!(st, 400, "id без пробелов");
    let (st, v) = call(&app, send("а ты кто?")).await;
    assert_eq!((st, v["model"].as_str()), (200, Some("qwen3-30b-a3b")), "{v}");
    assert_eq!(seen.lock().unwrap().last().unwrap()["model"], "qwen3-30b-a3b", "выбранная модель мини-чата — первой");
    assert!(e.fake.created.lock().unwrap().is_empty() && e.fake.sent.lock().unwrap().is_empty(), "куратор не будится: ни сессий, ни сообщений");
}

/// Долгая память мини-чата: с эмбеддингами BotHub старое сообщение по теме (за пределами последних
/// `CONTEXT`) попадает в системный промпт, постороннее — нет; без ключа — как раньше.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mini_chat_recalls_old_messages_on_topic() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "memory": { "summarizer": ["mini"] } }));
    let dd = e.desk.paths.data_dir.clone();
    std::fs::create_dir_all(&dd).unwrap();
    let store = json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo } }] });
    std::fs::write(dd.join("projects.json"), store.to_string()).unwrap();
    let (url, seen) = fake_line_proxy("[happy] Помню, конечно!").await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    put_outfit(&dd, "x");
    save(&dd, &Settings { enabled: true, ..Default::default() }).unwrap();
    let line = |role: &str, text: String| chat::Line { role: role.into(), text, ts: "2026-11-01T10:00:00Z".into(), model: String::new() };
    let mut items = vec![line("owner", "Мы с отцом ездили на рыбалку на Волгу".into()), line("avatar", "Котик на крыше мяукал до утра".into())];
    items.extend((0..chat::CONTEXT + 4).map(|i| line(if i % 2 == 0 { "owner" } else { "avatar" }, format!("сообщение номер {i} о погоде"))));
    std::fs::write(dir(&dd).join("chat.json"), json!({ "items": items }).to_string()).unwrap();
    let app = routes().with_state(e.desk.clone());
    let send = |t: &str| Request::post("/api/companion/chat").body(Body::from(json!({ "text": t, "project": "mega" }).to_string())).unwrap();
    let system = |n: usize| seen.lock().unwrap()[n]["messages"][0]["content"].as_str().unwrap().to_string();

    // Без эмбеддингов — ни старых сообщений, ни векторов.
    let (st, v) = call(&app, send("Помнишь рыбалку на Волгу с отцом?")).await;
    assert_eq!(st, 200, "{v}");
    assert!(!system(0).contains("рыбалку на Волгу") && !system(0).contains("Earlier in this chat"), "{}", system(0));
    assert!(!dir(&dd).join("chat.vec.json").exists());

    let bag = std::sync::Arc::new(crate::embed::fake::Bag::default());
    crate::embed::set_for_tests(&dd, bag.clone());
    let (st, v) = call(&app, send("Помнишь рыбалку на Волгу с отцом?")).await;
    assert_eq!(st, 200, "{v}");
    let s = system(1);
    assert!(s.contains("Earlier in this chat") && s.contains("- owner (2026-11-01): Мы с отцом ездили на рыбалку на Волгу"), "{s}");
    assert!(!s.contains("Котик на крыше"), "постороннее не подмешано: {s}");
    assert_eq!(seen.lock().unwrap()[1]["messages"].as_array().unwrap().len(), 1 + chat::CONTEXT, "последние сообщения — как раньше");
    // Старые сообщения не пересчитываются на следующем ходе.
    let before = bag.texts();
    call(&app, send("Помнишь рыбалку на Волгу с отцом?")).await;
    assert!(bag.texts() - before <= 3, "только запрос и вновь устаревшие строки: {}", bag.texts() - before);

    // Факты о хозяине по теме — первыми.
    let facts = vec!["Хозяина зовут Серж".to_string(), "Хозяин пьёт кофе без сахара".into(), "Рыбалка с отцом на Волге — любимое воспоминание".into()];
    let history = vec![line("owner", "Помнишь рыбалку с отцом?".into())];
    let r = chat::recall(&e.desk, &history, &facts).await;
    assert_eq!(r.facts, vec![2], "{r:?}");
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
    assert!(owner::pick_about(&facts, today, &r.facts)[0].starts_with("Рыбалка с отцом"));
    assert_eq!(owner::pick_about(&facts, today, &[]), owner::pick(&facts, today));
}

/// Фразы касаний: почти та же по смыслу в том же месте не копится (с эмбеддингами), далёкая — копится.
#[tokio::test]
async fn touch_lines_skip_near_duplicates_by_meaning() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let dd = e.desk.paths.data_dir.clone();
    let line = |key: &str, text: &str| touch_line::Saved { key: key.into(), warm: true, voice: "v".into(), text: text.into(), emotion: None };
    // Без эмбеддингов — почти повтор копится (точный — нет), как раньше.
    assert!(touch_line::remember_new(&e.desk, line("private", "Ой, хозяин, прямо в попку без предупреждения? Мурр")).await.unwrap());
    assert!(touch_line::remember_new(&e.desk, line("private", "Хозяин, прямо в попку без предупреждения? Мурр!")).await.unwrap());
    assert_eq!(touch_line::load_saved(&dd).len(), 2);

    crate::embed::set_for_tests(&dd, std::sync::Arc::new(crate::embed::fake::Bag::default()));
    let near = "Ой, хозяин, прямо в попку и без предупреждения? Мурр";
    assert!(crate::embed::cosine(&crate::embed::fake::Bag::vector(near), &crate::embed::fake::Bag::vector("Ой, хозяин, прямо в попку без предупреждения? Мурр")) >= crate::embed::SIMILAR);
    assert!(!touch_line::remember_new(&e.desk, line("private", near)).await.unwrap(), "почти повтор не добавлен");
    assert!(touch_line::remember_new(&e.desk, line("private", "Мрр, за ушком гладить можно сколько угодно")).await.unwrap(), "другая фраза добавлена");
    assert!(touch_line::remember_new(&e.desk, line("head.tap", near)).await.unwrap(), "в другом месте — своя");
    assert_eq!(touch_line::load_saved(&dd).len(), 4);
}
