use super::*;
use crate::board::tests::{env_with, new_task};

fn f(name: &str) -> Field {
    Field { name: name.into(), label: None, hint: None, multiline: false }
}

fn vals(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn env_merge_keeps_other_lines_and_escapes() {
    let existing = "# comment\nOTHER=1\nexport API_KEY=old\nKEEP=\"x\"\nPEM=\"line1\nline2\"\nTAIL=z";
    let fields = [f("API_KEY"), f("KEEP"), f("MISSING"), f("PEM"), f("NEW")];
    let values = vals(&[("API_KEY", "a b#c"), ("KEEP", ""), ("MISSING", ""), ("PEM", "p\"1\np2"), ("NEW", "it's $x")]);
    let (text, o) = render_env(existing, &fields, &values);
    assert_eq!(text, "# comment\nOTHER=1\nexport API_KEY='a b#c'\nKEEP=\"x\"\nPEM=\"p\\\"1\\np2\"\nTAIL=z\nNEW=\"it's \\$x\"\n");
    assert_eq!(o.written, ["API_KEY", "PEM", "NEW"]);
    assert_eq!(o.kept, ["KEEP"]);
    assert_eq!(o.skipped, ["MISSING"]);
    // Повтор ключа — остаётся одна строка.
    let (text, _) = render_env("A=1\nB=2\nA=3\n", &[f("A")], &vals(&[("A", "new")]));
    assert_eq!(text, "A=new\nB=2\n");
    assert_eq!(env_value("sk-abc_123"), "sk-abc_123");
    assert_eq!(env_value("a=b"), "'a=b'");
    assert_eq!(env_value(""), "''");
}

#[test]
fn json_merge_keeps_other_keys_in_order() {
    let existing = "{\n  \"other\": 1,\n  \"A\": \"old\",\n  \"nested\": {\"x\": true}\n}";
    let fields = [f("A"), f("B"), f("C"), f("nested")];
    let values = vals(&[("A", "q\"u\note"), ("B", "b"), ("C", ""), ("nested", "")]);
    let (text, o) = render_json(existing, &fields, &values).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["A"], "q\"u\note");
    assert_eq!(v["other"], 1);
    assert_eq!(v["nested"]["x"], true);
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["other", "A", "nested", "B"]);
    assert_eq!((o.written, o.kept, o.skipped), (vec!["A".to_string(), "B".into()], vec!["nested".to_string()], vec!["C".to_string()]));
    assert!(render_json("[1]", &fields, &values).is_err());
}

fn task_caller(id: &str) -> Caller {
    Caller { project: "mega".into(), role: Role::Task(id.into()), chat: None }
}

fn curator() -> Caller {
    Caller { project: "mega".into(), role: Role::Curator, chat: None }
}

fn secret_cards(desk: &Desk) -> Vec<Approval> {
    desk.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Secret).collect()
}

/// Все файлы под папкой: содержимое подряд.
fn dump(dir: &Path, out: &mut String) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            dump(&p, out);
        } else if let Ok(b) = std::fs::read(&p) {
            out.push_str(&String::from_utf8_lossy(&b));
        }
    }
}

const SECRET: &str = "sk-VERY-SECRET-7f3a9 q#1";

#[tokio::test(flavor = "multi_thread")]
async fn multi_key_env_written_once_and_value_never_leaks() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let t = crate::board::engine::create_task(d, "mega", new_task("ключи")).await.unwrap();
    std::fs::write(e.repo.join(".env"), "# mine\nOTHER=keep\nAPI_KEY=old\n").unwrap();
    let call = {
        let d = d.clone();
        let c = task_caller(&t.id);
        tokio::spawn(async move { crate::board::mcp::call(&d, &c, TOOL, &json!({ "path": ".env", "fields": ["API_KEY", { "name": "DB_PASS", "label": "Пароль БД" }, "EMPTY"], "note": "для теста", "wait_secs": 20 })).await })
    };
    let mut id = None;
    for _ in 0..100 {
        if let Some(r) = d.secret_files.pending().first() {
            id = Some(r.id.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = id.expect("запрос появился");
    // Один вызов с тремя полями — одна карточка.
    let cards = secret_cards(d);
    assert_eq!(cards.len(), 1);
    assert!(cards[0].summary.contains("API_KEY, DB_PASS, EMPTY"));
    let req = d.secret_files.get(&id).unwrap();
    assert_eq!(req.path, canonical(&e.repo).join(".env").to_string_lossy());
    assert_eq!(req.format, Format::Env);
    // В git и не игнорируется — предупреждение на карточке.
    let g = git_info(Path::new(&req.path));
    assert!(g.in_repo && !g.ignored);
    // «Разрешить» кнопкой (Telegram, уведомление) значения не запишет.
    let allow = crate::approvals::decide_as(d, &id, crate::approvals::Decision::Allow, "ui".into()).await;
    assert_eq!(allow.status(), 409);
    let res = save(d, &id, vals(&[("API_KEY", SECRET), ("DB_PASS", "pw with space"), ("EMPTY", "")]), SaveOpts { exclude: true, ..SaveOpts::default() }, "ui").await.unwrap();
    let out = call.await.unwrap().unwrap();
    assert_eq!(out, res);
    assert_eq!(out["status"], "written");
    assert_eq!(out["written"], json!(["API_KEY", "DB_PASS"]));
    assert_eq!(out["skipped"], json!(["EMPTY"]));
    assert_eq!(out["excluded"], true);
    let text = std::fs::read_to_string(e.repo.join(".env")).unwrap();
    assert_eq!(text, format!("# mine\nOTHER=keep\nAPI_KEY='{SECRET}'\nDB_PASS='pw with space'\n"));
    assert_eq!(out["bytes"], text.len());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(e.repo.join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(git_info(Path::new(&req.path)).ignored, "добавлен в .git/info/exclude");
    assert!(secret_cards(d).is_empty());
    crate::board::tests::settle().await;
    // Значения нет нигде: ответ инструмента, журнал доски, входящие куратора, карточки, данные на диске.
    let mut seen = out.to_string();
    seen.push_str(&serde_json::to_string(&*d.board.get("mega")).unwrap());
    seen.push_str(&serde_json::to_string(&d.approvals.pending()).unwrap());
    seen.push_str(&serde_json::to_string(&d.approvals.get(&id)).unwrap());
    seen.push_str(&serde_json::to_string(&crate::approvals::push_resolved_payload(&d.approvals.get(&id).unwrap())).unwrap());
    seen.push_str(&serde_json::to_string(&d.secret_files.pending()).unwrap());
    dump(&d.paths.data_dir, &mut seen);
    assert!(seen.contains("API_KEY") && seen.contains("секретный файл записан"));
    for v in [SECRET, "VERY-SECRET", "pw with space"] {
        assert!(!seen.contains(v), "значение утекло: {v}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn decline_writes_nothing_and_json_raw_rules() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let r = request(d, &curator(), &json!({ "path": "keys/new.env", "fields": ["A"] })).await.unwrap();
    assert_eq!(r["status"], "pending");
    let id = r["id"].as_str().unwrap().to_string();
    let reply = crate::approvals::decide_as(d, &id, crate::approvals::Decision::Deny, "telegram".into()).await;
    assert_eq!(reply.status(), 200);
    assert!(!e.repo.join("keys").exists());
    assert!(d.secret_files.pending().is_empty() && secret_cards(d).is_empty());
    assert!(save(d, &id, vals(&[("A", "x")]), SaveOpts::default(), "ui").await.is_err());

    // json: несколько ключей в существующий объект.
    std::fs::write(e.repo.join("cfg.json"), "{\"keep\": \"me\"}").unwrap();
    let r = request(d, &curator(), &json!({ "path": "cfg.json", "fields": ["token", "url"], "format": "json" })).await.unwrap();
    let res = save(d, r["id"].as_str().unwrap(), vals(&[("token", "t\"1"), ("url", "")]), SaveOpts::default(), "ui").await.unwrap();
    assert_eq!((res["written"].clone(), res["skipped"].clone()), (json!(["token"]), json!(["url"])));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(e.repo.join("cfg.json")).unwrap()).unwrap();
    assert_eq!(v, json!({ "keep": "me", "token": "t\"1" }));

    // raw: существующий файл — только с галочкой «перезаписать»; без неё карточка ждёт.
    std::fs::write(e.repo.join("key.json"), "old").unwrap();
    let r = request(d, &curator(), &json!({ "path": "key.json", "fields": [{ "name": "content", "multiline": true }] })).await.unwrap();
    let id = r["id"].as_str().unwrap();
    assert_eq!(r["format"], "raw");
    assert!(save(d, id, vals(&[("content", "{\"k\":1}")]), SaveOpts::default(), "ui").await.is_err());
    assert_eq!(std::fs::read_to_string(e.repo.join("key.json")).unwrap(), "old");
    assert_eq!(secret_cards(d).len(), 1);
    save(d, id, vals(&[("content", "{\"k\":1}")]), SaveOpts { overwrite: true, ..SaveOpts::default() }, "ui").await.unwrap();
    assert_eq!(std::fs::read_to_string(e.repo.join("key.json")).unwrap(), "{\"k\":1}");
    assert!(request(d, &curator(), &json!({ "path": "x", "fields": ["a", "b"], "format": "raw" })).await.is_err());
    assert!(request(d, &curator(), &json!({ "path": "x", "fields": ["bad key"], "format": "env" })).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_refused_outside_home_confirmed_and_restart_restores_card() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let data = d.paths.data_dir.clone();
    std::fs::create_dir_all(data.join("worktrees/mega/t1")).unwrap();
    for bad in [data.join("secrets.env").to_string_lossy().into_owned(), "~/.config/slvs/x.env".into(), format!("{}/../{}/a.env", e.repo.display(), data.strip_prefix(data.parent().unwrap()).unwrap().display())] {
        let err = request(d, &curator(), &json!({ "path": bad, "fields": ["A"] })).await.unwrap_err();
        assert!(format!("{err:#}").contains("внутренностях панели"), "{bad}: {err:#}");
    }
    // Worktree задач лежат в DATA_DIR — туда можно.
    let r = request(d, &curator(), &json!({ "path": data.join("worktrees/mega/t1/.env"), "fields": ["A"] })).await.unwrap();
    assert_eq!(r["status"], "pending");
    // Вне домашней папки — только с подтверждением.
    let other = tempfile::tempdir().unwrap();
    let r = request(d, &curator(), &json!({ "path": other.path().join("o.env"), "fields": ["A"] })).await.unwrap();
    let oid = r["id"].as_str().unwrap().to_string();
    assert!(outside_home(d, Path::new(&d.secret_files.get(&oid).unwrap().path)));
    assert!(save(d, &oid, vals(&[("A", "1")]), SaveOpts::default(), "ui").await.is_err());
    // Тот же путь тем же — та же карточка.
    let again = request(d, &curator(), &json!({ "path": other.path().join("o.env"), "fields": ["A", "B"] })).await.unwrap();
    assert_eq!(again["id"], oid.as_str());
    assert_eq!(secret_cards(d).len(), 2);

    // Перезапуск: карточки снова в «Ждут решения», запрос тот же.
    let d2 = Desk::new(d.paths.clone(), (*d.config()).clone(), d.env.clone());
    restore(&d2);
    assert_eq!(secret_cards(&d2).len(), 2);
    assert_eq!(d2.secret_files.get(&oid).unwrap().fields.len(), 2);
    save(&d2, &oid, vals(&[("A", "1"), ("B", "")]), SaveOpts { outside_home: true, ..SaveOpts::default() }, "ui").await.unwrap();
    assert_eq!(std::fs::read_to_string(other.path().join("o.env")).unwrap(), "A=1\n");
    let stored = std::fs::read_to_string(data.join(FILE)).unwrap();
    assert!(!stored.contains(&oid));
}
