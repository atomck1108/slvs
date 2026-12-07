use super::*;
use serde_json::json;

/// Строки транскрипта: ответ модели `msg` с вызовами `(id, name, input)`.
fn asst(msg: &str, calls: &[(&str, &str, Value)], tokens: u64) -> String {
    asst_m("claude-x", msg, calls, tokens)
}

fn asst_m(model: &str, msg: &str, calls: &[(&str, &str, Value)], tokens: u64) -> String {
    let content: Vec<Value> = calls.iter().map(|(id, n, i)| json!({ "type": "tool_use", "id": id, "name": n, "input": i })).collect();
    json!({ "type": "assistant", "isSidechain": false, "timestamp": "2026-11-10T07:00:00.000Z",
        "message": { "id": msg, "model": model, "content": content, "usage": { "input_tokens": 10, "cache_read_input_tokens": tokens - 20, "output_tokens": 10 } } })
    .to_string()
}

fn res(id: &str, text: &str) -> String {
    json!({ "type": "user", "isSidechain": false, "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": text }] } }).to_string()
}

fn prompt(text: &str) -> String {
    json!({ "type": "user", "isSidechain": false, "message": { "content": text } }).to_string()
}

fn bash(c: &str) -> Value {
    json!({ "command": c })
}

fn read(p: &str) -> Value {
    json!({ "file_path": p })
}

/// Сессия из ответов по одному вызову: `[(name, input)]`.
fn serial(calls: &[(&str, Value)]) -> String {
    serial_as("m", calls)
}

fn serial_as(pre: &str, calls: &[(&str, Value)]) -> String {
    let mut lines = vec![prompt("задача")];
    for (k, (n, i)) in calls.iter().enumerate() {
        let id = format!("{pre}t{k}");
        lines.push(asst(&format!("{pre}{k}"), &[(&id, n, i.clone())], 1000));
        lines.push(res(&id, "ok"));
    }
    lines.join("\n")
}

#[test]
fn trivial_commands() {
    assert!(trivial_command("ls -la src"));
    assert!(trivial_command("cd x && git status && git log --oneline -3 | head"));
    assert!(trivial_command("grep -rn foo src | wc -l"));
    assert!(trivial_command("sed -n 1,40p a.rs"));
    assert!(!trivial_command("sed -i s/a/b/ a.rs"));
    assert!(!trivial_command("cargo test"));
    assert!(!trivial_command("cat a > b"));
    assert!(!trivial_command("git commit -m x"));
    assert!(!trivial_command("find . -name x -delete"));
    assert!(!trivial_command("echo $(rm -rf x)"));
}

#[test]
fn parallel_calls_are_one_response() {
    // Как в настоящем транскрипте: блоки одного сообщения пишутся отдельными записями, результат
    // первого — между ними.
    let text = [prompt("go"), asst("m1", &[("a", "Bash", bash("pwd"))], 500), res("a", "/w"), asst("m1", &[("b", "Bash", bash("cat a.txt"))], 500), res("b", "x")].join("\n");
    let rs = parse(&text);
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].calls.len(), 2);
    assert!(rs[0].turn_start);
    let a = analyze(&rs, None);
    assert_eq!(a.total.single, 0);
    assert_eq!(a.total.wasted, 0);
    assert_eq!(a.total.calls_per_response, 2.0);
}

#[test]
fn fixture_transcripts_parse() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../desk-claude/tests/fixtures");
    let par = parse(&std::fs::read_to_string(dir.join("transcript_parallel.jsonl")).unwrap());
    let tool: Vec<&Response> = par.iter().filter(|r| !r.calls.is_empty()).collect();
    assert_eq!(tool.len(), 1, "{par:?}");
    assert_eq!(tool[0].calls.len(), 2);
    assert!(tool[0].tokens > 0);
    let one = parse(&std::fs::read_to_string(dir.join("transcript_bash.jsonl")).unwrap());
    assert_eq!(analyze(&one, None).total.wasted, 0);
}

#[test]
fn bash_chain_and_serial_reads() {
    let text = serial(&[("Bash", bash("ls")), ("Bash", bash("cat a")), ("Bash", bash("git status")), ("Read", read("/a.rs")), ("Grep", json!({ "pattern": "x" }))]);
    let a = analyze(&parse(&text), None);
    assert_eq!(a.total.bash_chain, 2);
    assert_eq!(a.total.serial, 2);
    assert_eq!(a.total.wasted, 4);
    assert_eq!(a.total.single_share, 1.0);
    assert_eq!(a.total.wasted_tokens, 4000);
    // Две одиночные чтения подряд — нормально (вторая может зависеть от первой).
    let a = analyze(&parse(&serial(&[("Grep", json!({ "pattern": "x" })), ("Read", read("/a.rs"))])), None);
    assert_eq!(a.total.wasted, 0);
}

#[test]
fn repeat_until_edit() {
    let text = serial(&[
        ("Read", read("/a.rs")),
        ("Edit", json!({ "file_path": "/a.rs" })),
        ("Read", read("/a.rs")),
        ("Bash", bash("cargo test")),
        ("Bash", bash("cargo test 2>&1 | tail -20")),
        ("Read", read("/a.rs")),
    ]);
    let a = analyze(&parse(&text), None);
    // Чтение после правки — не повтор; второй прогон тестов без правок — повтор; чтение после
    // тестов (исходник тот же) — повтор.
    assert_eq!(a.total.repeats, 2, "{:?}", a.examples);
    assert_eq!(a.examples[0].kind, Waste::Repeat);
    assert!(a.examples[0].what.contains("cargo test"));
}

#[test]
fn scripts_reset_repeats() {
    let text = serial(&[("Read", read("/a.rs")), ("Bash", bash("python3 fix.py")), ("Read", read("/a.rs")), ("Bash", bash("cargo fmt")), ("Read", read("/a.rs"))]);
    assert_eq!(analyze(&parse(&text), None).total.repeats, 0);
    assert!(may_edit("python3 - <<'EOF'\nx\nEOF") && may_edit("git commit -m x") && !may_edit("cargo test -p x"));
}

#[test]
fn turn_start_breaks_runs() {
    let mut lines = vec![];
    for k in 0..4 {
        lines.push(prompt("ещё"));
        lines.push(asst(&format!("m{k}"), &[(&format!("t{k}"), "Bash", bash("ls"))], 100));
    }
    assert_eq!(analyze(&parse(&lines.join("\n")), None).total.wasted, 0);
}

#[test]
fn big_outputs_and_whole_reads() {
    let big = "x".repeat(30_000);
    let text = [
        prompt("go"),
        asst("m1", &[("a", "Read", read("/big.rs")), ("b", "Read", json!({ "file_path": "/big2.rs", "offset": 1, "limit": 2000 }))], 100),
        res("a", &big),
        res("b", &big),
    ]
    .join("\n");
    let a = analyze(&parse(&text), None);
    assert_eq!(a.total.whole_reads, 1);
    assert_eq!(a.total.big_outputs, 2);
    assert_eq!(a.total.big_output_tokens, 15_000);
}

#[test]
fn sidechain_records_skipped() {
    let mut side: Value = serde_json::from_str(&asst("s1", &[("z", "Bash", bash("ls"))], 100)).unwrap();
    side["isSidechain"] = json!(true);
    let text = [prompt("go"), asst("m1", &[("a", "Bash", bash("ls"))], 100), side.to_string()].join("\n");
    assert_eq!(parse(&text).len(), 1);
}

#[test]
fn detect_patterns() {
    let reads: Vec<(&str, Value)> = (0..5).map(|k| ("Read", read(["/a", "/b", "/c", "/d", "/e"][k]))).collect();
    assert_eq!(detect(&parse(&serial(&reads))), Some(Pattern::Serial(5)));
    assert_eq!(detect(&parse(&serial(&reads[..4]))), None);
    let sh: Vec<(&str, Value)> = ["ls", "pwd", "cat a", "git log"].iter().map(|c| ("Bash", bash(c))).collect();
    assert_eq!(detect(&parse(&serial(&sh))), Some(Pattern::BashChain(4)));
    // Повтор — в одном ответе с другими тоже.
    let text = [prompt("go"), asst("m1", &[("a", "Bash", bash("git status")), ("b", "Read", read("/x"))], 100), asst("m2", &[("c", "Bash", bash("git status"))], 100), asst("m3", &[("d", "Bash", bash("git status"))], 100)].join("\n");
    match detect(&parse(&text)) {
        Some(Pattern::Repeat(3, what)) => assert!(what.contains("git status")),
        other => panic!("{other:?}"),
    }
    assert!(Pattern::Serial(5).hint().starts_with("[панель] Экономия вызовов:"));
}

#[test]
fn decide_rate_limits_by_turns() {
    let reads: Vec<(&str, Value)> = (0..6).map(|k| ("Read", read(&format!("/f{k}")))).collect();
    let mut text = serial(&reads);
    let rs = parse(&text);
    let (p, seen) = decide(&rs, None).expect("подсказка");
    assert_eq!(p, Pattern::Serial(6));
    // Сразу после подсказки — тишина, даже если образец повторился.
    let more = serial_as("n", &reads);
    text = format!("{text}\n{more}");
    assert!(decide(&parse(&text), Some(&seen)).is_none());
    // Через NUDGE_EVERY_TURNS ходов — снова.
    for k in 0..NUDGE_EVERY_TURNS {
        text.push_str(&format!("\n{}\n{}", prompt("ход"), asst(&format!("q{k}"), &[], 50)));
    }
    let more = serial_as("p", &reads);
    text = format!("{text}\n{more}");
    assert!(decide(&parse(&text), Some(&seen)).is_some());
}

#[test]
fn model_without_parallel_calls_is_not_blamed() {
    // Модель через прокси ни разу не отправила вызовы вместе — «по одному» ей не засчитывается.
    let mut lines = vec![prompt("go")];
    for k in 0..12 {
        lines.push(asst_m("grok-zz-test", &format!("g{k}"), &[(&format!("gt{k}"), "Read", read(&format!("/f{k}")))], 100));
    }
    let a = analyze(&parse(&lines.join("\n")), None);
    let s = &a.models["grok-zz-test"];
    assert!(s.no_parallel);
    assert_eq!(s.serial, 0);
    assert!(detect(&parse(&lines.join("\n"))).is_none());
    assert_eq!(a.providers()["grok"].calls, 12);
    // Та же модель, раз отправившая два вызова вместе, — уже умеет.
    let mut lines = vec![prompt("go"), asst_m("gpt-zz-test", "x", &[("a", "Read", read("/a")), ("b", "Read", read("/b"))], 100)];
    for k in 0..4 {
        lines.push(asst_m("gpt-zz-test", &format!("o{k}"), &[(&format!("ot{k}"), "Read", read(&format!("/o{k}")))], 100));
    }
    let a = analyze(&parse(&lines.join("\n")), None);
    assert_eq!(a.models["gpt-zz-test"].serial, 3);
    assert!(!a.models["gpt-zz-test"].no_parallel);
}

#[test]
fn cost_by_price_table_and_route() {
    let text = serial(&[("Bash", bash("ls")), ("Bash", bash("pwd"))]);
    let rs = with_route(&parse(&text), Some("bothub"));
    assert_eq!(rs[0].model, "bothub/claude-x");
    let mut prices = super::super::prices::CostSettings::default();
    prices.prices = vec![super::super::prices::Price { model: "bothub/claude-x".into(), input: 1e6, output: 1e6, cache_read: 1e5, cache_write: 1e6, ..Default::default() }];
    let mut a = analyze(&rs, Some(&prices));
    // Ход: 10 вход + 10 выход по $1 за токен, 980 кэша по $0.1 = $118.
    assert_eq!(a.total.cost, 236.0);
    assert_eq!(a.total.wasted_cost, 118.0);
    assert_eq!(a.total.unpriced, 0);
    let mut f = HashMap::new();
    f.insert("bothub/claude-x".to_string(), 0.5);
    apply_factors(&mut a, &f);
    assert_eq!(a.total.wasted_cost, 59.0);
    assert_eq!(analyze(&rs, None).total.unpriced, 2);
}

#[test]
fn prompt_override_by_model_pattern() {
    let e = json!({ "efficiencyPromptOverrides": { "*gpt*": "Шли все чтения одним ответом.", "gpt-5-mini": "Коротко.", "*gemini*": "" } });
    assert_eq!(prompt_override(&e, Some("cursor/gpt-5")).as_deref(), Some("Шли все чтения одним ответом."));
    assert_eq!(prompt_override(&e, Some("gpt-5-mini")).as_deref(), Some("Коротко."));
    assert_eq!(prompt_override(&e, Some("gemini-3-pro")), None);
    assert_eq!(prompt_override(&e, Some("claude-opus-5-5")), None);
    assert_eq!(prompt_override(&json!({}), Some("gpt-5")), None);
}

/// Замер по настоящим транскриптам: `SLVS_EFFICIENCY_DIR=~/.claude/projects cargo test … -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_real_transcripts() {
    let Ok(dir) = std::env::var("SLVS_EFFICIENCY_DIR") else { return };
    let mut files = Vec::new();
    let mut stack = vec![PathBuf::from(dir)];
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
    let mut all = Analysis::default();
    for f in &files {
        all.merge(&analyze(&parse(&std::fs::read_to_string(f).unwrap_or_default()), None));
    }
    println!("файлов {}\n{}", files.len(), serde_json::to_string_pretty(&json!({ "total": all.total, "models": all.models, "providers": all.providers(), "examples": all.examples })).unwrap());
}
