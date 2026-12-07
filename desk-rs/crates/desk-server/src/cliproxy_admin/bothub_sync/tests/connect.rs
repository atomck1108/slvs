use super::*;

/// «Подключить»: чужой ключ — понятный отказ без утечки ключа; свой — число моделей.
#[tokio::test]
async fn check_key_explains_rejection_and_counts_models() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let (f, base) = fake(vec![]).await;
    *f.upstream.lock().unwrap() = (200, strs(&["gpt-5.5", "claude-sonnet-5.5", "grok-4.7"]));
    let url = format!("{base}/v1");
    assert_eq!(check_key(&ctx, &url, KEY).await.unwrap(), 3);
    let err = check_key(&ctx, &url, "bh-wrong-key-999999").await.unwrap_err().to_string();
    assert!(err.contains("не принял ключ"), "{err}");
    assert!(!err.contains("bh-wrong-key-999999"), "{err}");
    // Адрес, где никто не слушает: «не отвечает», тоже без ключа.
    let err = check_key(&ctx, "http://127.0.0.1:1/v1", KEY).await.unwrap_err().to_string();
    assert!(err.contains("не отвечает"), "{err}");
    assert!(!err.contains(KEY), "{err}");
}

/// Ключ BotHub → провайдер в CLIProxy → CLIProxy сам перечитывает конфиг (не сразу) → модели
/// Bothub в выборе модели панели (кэш свежий) → фронт получает `models-changed`. Без перезапусков.
#[tokio::test]
async fn connect_waits_for_hot_reload_without_restart() {
    let (_dir, desk, ctx, cpx, live, new_base) = connect_panel(Some(3)).await;
    let mut rx = desk.bus.subscribe();
    let restarted = Arc::new(Mutex::new(false));
    let r = restarted.clone();
    let c = connect_desk(&desk, &ctx, &no_catalog(), KEY, &new_base, Duration::from_secs(15), move || async move {
        *r.lock().unwrap() = true;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(c.pickup, Some(Pickup::HotReload), "{c:?}");
    assert!(!*restarted.lock().unwrap(), "CLIProxy перечитал конфиг сам — перезапуска нет");
    assert!(live.lock().unwrap().gets > 3, "панель дождалась hot-reload опросом /v1/models");
    assert_eq!((c.visible, c.warning), (Some(6), false), "{}", c.summary);
    assert_eq!(cpx.lock().unwrap()[0]["prefix"], "bothub");
    assert!(got_models_changed(&mut rx), "фронт обновляет список без перезагрузки");
    let cached = crate::models::model_list(&desk, false).await.unwrap();
    assert_eq!(count_bothub(&cached.models), 6, "в кэше панели уже модели Bothub");
}

/// CLIProxy не перечитал конфиг за отведённое время: запасной путь — перезапуск, и модели
/// появляются после него; итог говорит о перезапуске.
#[tokio::test]
async fn connect_restarts_proxy_only_when_hot_reload_fails() {
    let (_dir, desk, ctx, cpx, live, new_base) = connect_panel(None).await;
    let mut rx = desk.bus.subscribe();
    let (written, l) = (cpx.clone(), live.clone());
    let c = connect_desk(&desk, &ctx, &no_catalog(), KEY, &new_base, Duration::from_secs(2), move || async move {
        l.lock().unwrap().compat = written.lock().unwrap().clone();
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(c.pickup, Some(Pickup::Restart), "{c:?}");
    assert_eq!(c.visible, Some(6));
    assert!(!c.warning && c.summary.contains("перезапущен"), "{}", c.summary);
    assert!(got_models_changed(&mut rx));
}

/// Чистая установка (как на Windows после установщика): провайдера нет, `keys.env` ещё нет, ключ
/// управления панель видит только через своё окружение (`DATA_DIR/keys.env`), путь с пробелом
/// и кириллицей. «Подключить» заводит `bothub` с префиксом — модели в списке подписаны Bothub,
/// и одноимённая модель учётки CLIProxy остаётся отдельной строкой.
#[tokio::test]
async fn connect_on_clean_install_names_models_bothub() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = test_ctx(&dir.path().join("Мои файлы"));
    ctx.fallback_keys.insert(super::super::super::core::MANAGEMENT_KEY.into(), "mk".into());
    let (bh, bh_base) = fake(vec![]).await;
    *bh.upstream.lock().unwrap() = (200, bothub_ids());
    let (cpx, cpx_base) = fake_cliproxy(json!([])).await;
    let new_base = format!("{bh_base}/v1");
    assert_eq!(count_bothub(&panel_list(&cpx_base).await), 0, "новый проект: моделей Bothub ещё нет");

    let c = connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await.unwrap();
    assert!(c.provider_added && c.prefix == "bothub" && c.upstream == 6, "{c:?}");
    assert!(c.report.ok && c.report.total == 6 && !c.report.prefix_fixed, "{:?}", c.report);
    let p = cpx.lock().unwrap()[0].clone();
    assert_eq!((p["name"].as_str(), p["prefix"].as_str()), (Some("bothub"), Some("bothub")));
    assert_eq!(p["api-key-entries"][0]["api-key"], KEY);
    let keys = std::fs::read_to_string(&ctx.keys_file).unwrap();
    assert!(keys.lines().any(|l| l == format!("{KEY_NAME}={KEY}")), "ключ сохранён в keys.env");
    assert!(c.base_url_fixed.is_none(), "конфига нет — адрес панели не трогается");

    let list = panel_list(&cpx_base).await;
    assert_eq!(count_bothub(&list), 6);
    for m in list.iter().filter(|m| m.id.starts_with("bothub/")) {
        assert_eq!(m.provider, "bothub", "{m:?}");
        assert!(crate::models::agent_label(Some(&m.id)).contains("Bothub"), "{}", m.id);
    }
    assert_eq!(by_suffix(&list, "gpt-5.5"), [("gpt-5.5", "openai"), ("bothub/gpt-5.5", "bothub")], "дубль от двух провайдеров — две строки");

    // Повторное «Подключить» — ключ обновлён, префикс и модели на месте.
    let c = connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await.unwrap();
    assert!(!c.provider_added && c.report.added.is_empty() && c.prefix == "bothub", "{c:?}");
    assert_eq!(cpx.lock().unwrap().as_array().unwrap().len(), 1);
}

/// «Обновить ключ» у провайдера без префикса: префикс возвращён, итог об этом говорит.
#[tokio::test]
async fn connect_reports_restored_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = test_ctx(dir.path());
    ctx.fallback_keys.insert(super::super::super::core::MANAGEMENT_KEY.into(), "mk".into());
    let (bh, bh_base) = fake(vec![]).await;
    *bh.upstream.lock().unwrap() = (200, bothub_ids());
    let old = json!([{ "name": "bothub", "base-url": format!("{bh_base}/v1"), "prefix": "", "api-key-entries": [{ "api-key": "bh-old" }], "models": [{ "name": "deepseek-v4", "alias": "deepseek-v4" }] }]);
    let (cpx, cpx_base) = fake_cliproxy(old).await;
    let mut c = connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, "http://unused/v1").await.unwrap();
    assert!(!c.provider_added && c.report.prefix_fixed, "{c:?}");
    assert_eq!(cpx.lock().unwrap()[0]["prefix"], "bothub");
    c.visible = Some(count_bothub(&panel_list(&cpx_base).await));
    finish(&mut c);
    assert!(!c.warning && c.summary.contains("Префикс bothub/ возвращён"), "{}", c.summary);
}

/// Каждая остановка «Подключить» — свой код и понятный текст, ключ в тексте не появляется.
#[tokio::test]
async fn connect_explains_each_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = test_ctx(dir.path());
    let (bh, bh_base) = fake(vec![]).await;
    *bh.upstream.lock().unwrap() = (200, bothub_ids());
    let (_cpx, cpx_base) = fake_cliproxy(json!([])).await;
    let new_base = format!("{bh_base}/v1");
    let code = |r: Result<Connected, ConnectError>| {
        let e = r.unwrap_err();
        assert!(!e.message.contains(KEY) && !e.message.contains("bh-wrong-key"), "{e:?}");
        e.code
    };

    let wrong = connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), "bh-wrong-key-999999", &new_base).await;
    assert_eq!(code(wrong), "bothub-rejected");
    assert!(!ctx.keys_file.exists(), "чужой ключ не сохраняется");
    *bh.upstream.lock().unwrap() = (402, vec![]);
    assert_eq!(code(connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await), "bothub-payment");
    *bh.upstream.lock().unwrap() = (200, bothub_ids());

    let mut d = running(&cpx_base);
    d.reachable = false;
    d.binary = None;
    assert_eq!(code(connect_with(&ctx, &d, &ctx.data_dir, &no_catalog(), KEY, &new_base).await), "cliproxy-missing");
    assert!(std::fs::read_to_string(&ctx.keys_file).unwrap().contains(KEY_NAME), "проверенный ключ сохранён и без CLIProxy");
    d.binary = Some(PathBuf::from("cli-proxy-api.exe"));
    assert_eq!(code(connect_with(&ctx, &d, &ctx.data_dir, &no_catalog(), KEY, &new_base).await), "cliproxy-stopped");

    assert_eq!(code(connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await), "no-management-key");
    ctx.fallback_keys.insert(super::super::super::core::MANAGEMENT_KEY.into(), "not-the-key".into());
    assert_eq!(code(connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await), "management-rejected");
    ctx.fallback_keys.insert(super::super::super::core::MANAGEMENT_KEY.into(), "mk".into());
    assert!(connect_with(&ctx, &running(&cpx_base), &ctx.data_dir, &no_catalog(), KEY, &new_base).await.is_ok());
}

/// Строка итога: число моделей в выборе или причина, почему их там нет.
#[test]
fn connect_summary_names_count_or_reason() {
    let report = Report { ok: true, total: 48, upstream: 300, ..Report::default() };
    let mut c = Connected { provider_added: true, prefix: "bothub".into(), upstream: 300, report, visible: Some(48), list_error: None, summary: String::new(), warning: false, base_url_fixed: None, pickup: None };
    finish(&mut c);
    assert!(!c.warning && c.summary.contains("у BotHub 300 моделей") && c.summary.contains("в выборе модели — 48"), "{}", c.summary);
    c.visible = Some(0);
    c.list_error = Some("CLIProxy ответил 401".into());
    finish(&mut c);
    assert!(c.warning && c.summary.contains("в выборе модели их нет — CLIProxy ответил 401"), "{}", c.summary);
}
