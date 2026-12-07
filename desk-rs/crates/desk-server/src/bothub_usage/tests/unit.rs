use super::*;

#[test]
fn config_from_layers_and_env() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = crate::config::tests::fake_env(tmp.path());
    let c = BothubConfig::from_config(&Value::Null, &env);
    assert_eq!(c, BothubConfig::default());
    let v = json!({"upstream": "https://x/v1/", "modelPrefix": "bh:", "costLabel": "₽", "balanceUrl": null, "includeUsage": false});
    let c = BothubConfig::from_config(&v, &env);
    assert_eq!((c.upstream.as_str(), c.model_prefix.as_str(), c.cost_label.as_str()), ("https://x/v1", "bh:", "₽"));
    assert_eq!((c.balance_url, c.include_usage, c.stream_usage), (None, false, true));
    env.vars.insert("BOTHUB_UPSTREAM".into(), "http://127.0.0.1:1/v1".into());
    assert_eq!(BothubConfig::from_config(&v, &env).upstream, "http://127.0.0.1:1/v1");
    assert!(cfg().is_bothub_model(Some("BotHub/gpt-5.4")));
    assert!(!cfg().is_bothub_model(Some("gpt-5.4")) && !cfg().is_bothub_model(None));
}

#[test]
fn injects_include_usage_only_into_generation_bodies() {
    let c = cfg();
    let (body, info) = prepare_body(br#"{"model":"gpt-5","messages":[]}"#, "chat/completions", &c);
    let v: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    assert_eq!(v["bothub"], json!({"includeUsage": true}));
    assert!(v.get("stream_options").is_none());
    assert_eq!(info, RequestInfo { model: Some("gpt-5".into()), stream: false });
    // Ключи остаются в исходном порядке, новый — в конце.
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["model", "messages", "bothub"]);

    // Поток chat/completions: ещё stream_options.include_usage.
    let (body, info) = prepare_body(br#"{"model":"m","stream":true,"stream_options":{"x":1}}"#, "chat/completions", &c);
    let v: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    assert_eq!(v["stream_options"], json!({"x": 1, "include_usage": true}));
    assert!(info.stream);
    // Responses API stream_options не знает.
    let (body, _) = prepare_body(br#"{"model":"m","stream":true}"#, "responses", &c);
    assert!(serde_json::from_slice::<Value>(&body.unwrap()).unwrap().get("stream_options").is_none());

    // Клиент уже решил сам — тело не трогаем.
    for b in [
        r#"{"model":"m","bothub":{"includeUsage":false}}"#,
        r#"{"model":"m","bothub":{"include_usage":true}}"#,
        r#"{"model":"m","stream":true,"bothub":{"includeUsage":true},"stream_options":{"include_usage":false}}"#,
    ] {
        assert_eq!(prepare_body(b.as_bytes(), "chat/completions", &c).0, None, "{b}");
    }
    // Чужой объект bothub дополняется.
    let (body, _) = prepare_body(br#"{"model":"m","bothub":{"return_base64":true}}"#, "images/generations", &c);
    assert_eq!(serde_json::from_slice::<Value>(&body.unwrap()).unwrap()["bothub"], json!({"return_base64": true, "includeUsage": true}));
    // Не JSON и не генерация — как есть.
    assert_eq!(prepare_body(b"not json", "chat/completions", &c), (None, RequestInfo::default()));
    // multipart правки картинки: тело как есть, модель из формы.
    let form = b"--xx\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nmake it green\r\n--xx\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-image-2.5\r\n--xx\r\nContent-Disposition: form-data; name=\"image\"; filename=\"a.png\"\r\n\r\n\x89PNG\r\n--xx--\r\n";
    assert_eq!(prepare_body(form, "images/edits", &c), (None, RequestInfo { model: Some("gpt-image-2.5".into()), stream: false }));
    assert_eq!(prepare_body(b"--xx\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nx\r\n--xx--", "images/edits", &c).1.model, None);
    assert_eq!(prepare_body(br#"[1]"#, "x", &c).0, None);
    assert_eq!(prepare_body(br#"{"input":"x"}"#, "moderations", &c).0, None);
    // Выключено в конфиге.
    let off = BothubConfig { include_usage: false, stream_usage: false, ..cfg() };
    assert_eq!(prepare_body(br#"{"model":"m","stream":true}"#, "chat/completions", &off).0, None);
}

#[test]
fn extracts_usage_from_documented_shapes() {
    let mut f = Found::default();
    extract_usage(&serde_json::from_str(DOC_RESPONSE).unwrap(), &mut f);
    assert_eq!(f.prompt_tokens, Some(29));
    assert_eq!(f.completion_tokens, Some(19));
    assert_eq!(f.total_tokens, Some(48));
    assert_eq!((f.cached_tokens, f.cache_write_tokens, f.reasoning_tokens), (Some(5), Some(2), Some(3)));
    assert_eq!(f.cost, Some(0.00372));
    assert_eq!(f.caps, Some(1234.5));
    assert_eq!(f.is_byok, Some(false));
    assert_eq!(f.model.as_deref(), Some("anthropic/claude-4.7-opus-fast-20260512"));
    assert_eq!(f.provider.as_deref(), Some("Anthropic"));
    assert_eq!(f.id.as_deref(), Some("gen-1779989130-XaEliNRQ9QbSu4dyJgr3"));

    // Replicate-шлюз: usage.bothub.caps без токенов.
    let mut f = Found::default();
    extract_usage(&json!({"url": "https://x", "usage": {"bothub": {"caps": 45000}}}), &mut f);
    assert_eq!(f.caps, Some(45000.0));
    assert!(f.has_usage());
    // bothub верхнего уровня, капсы строкой; музыка: usage.caps.
    let mut f = Found::default();
    extract_usage(&json!({"bothub": {"caps": "12.5"}}), &mut f);
    assert_eq!(f.caps, Some(12.5));
    let mut f = Found::default();
    extract_usage(&json!({"usage": {"caps": 7}}), &mut f);
    assert_eq!(f.caps, Some(7.0));
    // Responses API (response.completed): input/output_tokens.
    let mut f = Found::default();
    extract_usage(
        &json!({"type": "response.completed", "response": {"model": "gpt-5", "usage": {"input_tokens": 10, "output_tokens": 4, "input_tokens_details": {"cached_tokens": 1}, "cost": 0.5}}}),
        &mut f,
    );
    assert_eq!((f.prompt_tokens, f.completion_tokens, f.cached_tokens, f.cost), (Some(10), Some(4), Some(1), Some(0.5)));
    assert_eq!(f.model.as_deref(), Some("gpt-5"));
    // Без usage — ничего о расходе.
    let mut f = Found::default();
    extract_usage(&json!({"choices": [], "usage": null}), &mut f);
    assert!(!f.has_usage());
}

fn sse(parts: &[&str]) -> Found {
    let mut s = Sniffer::new(true, false);
    for p in parts {
        s.feed(p.as_bytes());
    }
    s.finish()
}

#[test]
fn sniffs_usage_from_sse_split_anywhere() {
    let text = concat!(
        "data: {\"id\":\"gen-1\",\"model\":\"openai/gpt-5\",\"choices\":[{\"delta\":{\"content\":\"При\"}}]}\r\n\r\n",
        ": keep-alive\n\n",
        "data: {\"id\":\"gen-1\",\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20,\"cost\":0.25,\"bothub\":{\"caps\":321}}}\n\n",
        "data: [DONE]\n\n"
    );
    // Режем по одному байту и кусками — результат тот же.
    for size in [1usize, 3, 7, 64, text.len()] {
        let bytes = text.as_bytes();
        let mut s = Sniffer::new(true, false);
        for c in bytes.chunks(size) {
            s.feed(c);
        }
        let f = s.finish();
        assert_eq!((f.prompt_tokens, f.completion_tokens, f.cost, f.caps), (Some(100), Some(20), Some(0.25), Some(321.0)), "size {size}");
        assert_eq!(f.model.as_deref(), Some("openai/gpt-5"));
    }
    // Последняя строка без перевода строки тоже разбирается.
    assert_eq!(sse(&["data: {\"usage\":{\"cost\":1}}"]).cost, Some(1.0));
    // Капсы отдельным чанком после usage.
    let f = sse(&["data: {\"usage\":{\"cost\":2,\"prompt_tokens\":1}}\n\n", "data: {\"bothub\":{\"caps\":9}}\n\n"]);
    assert_eq!((f.cost, f.caps), (Some(2.0), Some(9.0)));
    // Сжатый ответ не разбирается; JSON без SSE — целиком в конце.
    let mut s = Sniffer::new(false, true);
    s.feed(DOC_RESPONSE.as_bytes());
    assert!(!s.finish().has_usage());
    let mut s = Sniffer::new(false, false);
    for c in DOC_RESPONSE.as_bytes().chunks(10) {
        s.feed(c);
    }
    assert_eq!(s.finish().cost, Some(0.00372));
}

#[test]
fn attribution_rules() {
    use SessionStatus::*;
    let c = cfg();
    let a = session("a", "mega", Running, Some("bothub/gpt-5.4"));
    let b = session("b", "mega", Running, Some("bothub/deepseek-v4-pro"));
    let x = session("x", "kiosk", Running, Some("opus"));
    let idle = session("i", "kiosk", Idle, Some("bothub/gpt-5.4"));

    // Заголовок Claude Code главнее всего.
    let r = attribute(Some("sdk-b"), &[a.clone(), b.clone()], None, &c);
    assert_eq!((r.session.as_deref(), r.project.as_deref(), r.how), (Some("b"), Some("mega"), "header"));
    // Заголовок прошлой (закрытой) сессии: проект из sessions.json.
    let r = attribute(Some("old"), std::slice::from_ref(&a), Some("kiosk".into()), &c);
    assert_eq!((r.session, r.sdk_session.as_deref(), r.project.as_deref(), r.how), (None, Some("old"), Some("kiosk"), "header"));

    // Одна сессия bothub/* выполняет ход — она; простаивающие и чужие модели не считаются.
    let r = attribute(None, &[a.clone(), x.clone(), idle.clone()], None, &c);
    assert_eq!((r.session.as_deref(), r.sdk_session.as_deref(), r.how), (Some("a"), Some("sdk-a"), "single"));
    // Две сессии bothub/* в одном проекте — только проект.
    let r = attribute(None, &[a.clone(), b.clone(), x.clone()], None, &c);
    assert_eq!((r.session, r.project.as_deref(), r.how), (None, Some("mega"), "project"));
    // Разные проекты — не определено.
    let y = session("y", "kiosk", Running, Some("bothub/gpt-5.4"));
    assert_eq!(attribute(None, &[a.clone(), y], None, &c).how, "none");
    // Сессий bothub/* нет (модель под алиасом CLIProxy): проект работающих сессий.
    let r = attribute(None, &[x.clone(), idle.clone()], None, &c);
    assert_eq!((r.session, r.project.as_deref(), r.how), (None, Some("kiosk"), "project"));
    assert_eq!(attribute(None, &[x, session("z", "mega", Running, None)], None, &c).how, "none");
    assert_eq!(attribute(None, &[idle], None, &c), Attribution { how: "none", ..Default::default() });
}

fn rec(ts: &str, project: Option<&str>, model: &str, cost: Option<f64>, caps: Option<f64>) -> UsageRecord {
    UsageRecord {
        ts: ts.into(),
        model: Some(model.into()),
        endpoint: "chat/completions".into(),
        status: 200,
        complete: true,
        prompt_tokens: Some(10),
        completion_tokens: Some(2),
        cost,
        caps,
        project: project.map(String::from),
        attribution: if project.is_some() { "single" } else { "none" }.into(),
        ..Default::default()
    }
}

#[test]
fn store_persists_monthly_jsonl() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("usage");
    let store: UsageStore = UsageStore::new(dir.clone(), "bothub");
    let now = Utc::now();
    let ts = crate::util::iso(now);
    store.append(rec(&ts, Some("mega"), "bothub/gpt-5.4", Some(0.1), Some(5.0))).unwrap();
    store.append(rec(&ts, None, "bothub/gpt-5.4", None, None)).unwrap();
    let file = dir.join(format!("bothub-{}.jsonl", now.format("%Y-%m")));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), 2);
    let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(first["caps"], 5.0);
    assert_eq!(first["project"], "mega");
    assert!(first.get("upstreamModel").is_none(), "пустые поля не пишутся: {first}");
    // Новое хранилище читает файл; битая строка и старые записи пропускаются.
    std::fs::write(&file, format!("{text}{{oops\n{}\n", serde_json::to_string(&rec("2001-01-01T00:00:00.000Z", None, "m", None, None)).unwrap())).unwrap();
    let again: UsageStore = UsageStore::new(dir, "bothub");
    let records = again.records();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].cost, Some(0.1));
    // Дописанное после загрузки видно без перечитывания и не задваивается.
    again.append(rec(&ts, Some("kiosk"), "m", Some(1.0), None)).unwrap();
    assert_eq!(again.records().len(), 3);
    let fresh: UsageStore = UsageStore::new(tmp.path().join("usage"), "bothub");
    fresh.append(rec(&ts, None, "m", None, None)).unwrap();
    assert_eq!(fresh.records().len(), 4);
}

#[test]
fn summary_by_day_project_model() {
    let now: DateTime<Utc> = "2026-11-11T10:00:00Z".parse().unwrap();
    // UTC+3: 2026-11-10T21:30Z — уже 11 ноября по местному времени.
    let tz = FixedOffset::east_opt(3 * 3600).unwrap();
    let records = vec![
        rec("2026-10-01T00:00:00.000Z", Some("mega"), "a", Some(100.0), None), // старше 30 дней
        rec("2026-10-20T12:00:00.000Z", Some("mega"), "a", Some(1.0), Some(10.0)),
        rec("2026-11-06T12:00:00.000Z", Some("kiosk"), "b", Some(2.0), None),
        rec("2026-11-10T20:30:00.000Z", None, "a", None, Some(3.0)), // 23:30 по UTC+3 — вчера
        rec("2026-11-10T21:30:00.000Z", Some("mega"), "b", Some(0.5), Some(4.0)),
        rec("2026-11-11T09:00:00.000Z", Some("mega"), "a", Some(0.25), None),
        rec("2026-11-12T00:00:00.000Z", Some("mega"), "a", Some(9.0), None), // из будущего
    ];
    let names = HashMap::from([("mega".to_string(), "Gearsmiths".to_string())]);
    let (today, week, month, projects, models, recent) = summarize(&records, now, tz, &names, 3);
    assert_eq!((today.requests, today.cost, today.caps, today.with_caps), (2, 0.75, 4.0, 1));
    assert_eq!((week.requests, week.cost, week.caps), (4, 2.75, 7.0));
    assert_eq!((month.requests, month.cost, month.caps, month.with_cost), (5, 3.75, 17.0, 4));
    assert_eq!(month.prompt_tokens, 50);
    let p: Vec<(&str, &str, f64, f64)> = projects.iter().map(|g| (g.key.as_str(), g.label.as_str(), g.totals.caps, g.totals.cost)).collect();
    assert_eq!(p, [("mega", "Gearsmiths", 14.0, 1.75), ("", "не определено", 3.0, 0.0), ("kiosk", "kiosk", 0.0, 2.0)]);
    let m: Vec<(&str, u64)> = models.iter().map(|g| (g.key.as_str(), g.totals.requests)).collect();
    assert_eq!(m, [("a", 3), ("b", 2)]);
    assert_eq!(recent.iter().map(|r| r.ts.as_str()).collect::<Vec<_>>(), ["2026-11-12T00:00:00.000Z", "2026-11-11T09:00:00.000Z", "2026-11-10T21:30:00.000Z"]);
    let json = serde_json::to_value(&projects[0]).unwrap();
    assert_eq!(json["withCaps"], 2, "{json}");
}

#[test]
fn balance_shapes() {
    assert_eq!(balance_from(&json!({"id": "u", "subscription": {"balance": 1500.5}})), Some(1500.5));
    assert_eq!(balance_from(&json!({"user": {"subscription": {"balance": "42"}}})), Some(42.0));
    assert_eq!(balance_from(&json!({"id": "u"})), None);
}
