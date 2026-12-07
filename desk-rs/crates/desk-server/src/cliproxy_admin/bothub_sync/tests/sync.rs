use super::*;

#[tokio::test]
async fn sync_adds_new_model_and_never_leaks_key() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let manual = vec![pm("gpt-6-sol", Some("gpt-6-sol")), pm("qwen3.8-flash", Some("qwen3.8-flash"))];
    let (f, base) = fake(manual.clone()).await;
    let api = Api { ctx: &ctx, base: base.clone(), client_key: None, management_key: Some("mk".into()) };
    let inputs = Inputs { catalog_url: None, relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] };
    let data = ctx.data_dir.clone();
    *f.upstream.lock().unwrap() = (200, strs(&["gpt-6-sol", "qwen3.8-flash", "gpt-5.5", "deepseek-v4-flash", "glm-5.3", "dall-e-4"]));

    // Пробный прогон: ничего не меняет.
    let r = sync(&api, &data, &inputs, "manual", true).await;
    assert!(r.ok, "{r:?}");
    assert_eq!(r.added, ["glm-5.3"]);
    assert_eq!(r.upstream_models.len(), 6);
    assert_eq!(*f.patches.lock().unwrap(), 0);
    assert!(!ledger_path(&data).exists());

    let r = sync(&api, &data, &inputs, "start", false).await;
    assert!(r.ok && r.added == ["glm-5.3"] && r.removed.is_empty(), "{r:?}");
    assert_eq!(names(&provider_models(&f)), ["gpt-6-sol", "qwen3.8-flash", "glm-5.3"]);
    assert_eq!(load(&data).auto, ["glm-5.3"]);

    // У Bothub вышла glm-6: своя glm-5.3 уходит, ручные — на месте; повтор ничего не трогает.
    f.upstream.lock().unwrap().1.push("glm-6".into());
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert_eq!((r.added.as_slice(), r.removed.as_slice()), (&["glm-6".to_string()][..], &["glm-5.3".to_string()][..]));
    assert_eq!(names(&provider_models(&f)), ["gpt-6-sol", "qwen3.8-flash", "glm-6"]);
    let patches = *f.patches.lock().unwrap();
    sync(&api, &data, &inputs, "schedule", false).await;
    assert_eq!(*f.patches.lock().unwrap(), patches, "без изменений провайдер не пишется");
    assert_eq!(f.config.lock().unwrap()[0]["api-key-entries"][0]["api-key"], KEY, "ключ провайдера на месте");

    // Сбой Bothub и короткий ответ: список прежний, ошибка в учёте, ключа нигде нет.
    let before = provider_models(&f);
    *f.upstream.lock().unwrap() = (500, vec![]);
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(!r.ok && r.error.as_deref().unwrap().contains("500"), "{r:?}");
    *f.upstream.lock().unwrap() = (200, strs(&["glm-7", "gpt-7"]));
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(!r.ok && r.error.as_deref().unwrap().contains("меньше"), "{r:?}");
    assert_eq!(provider_models(&f), before);
    assert_eq!(*f.patches.lock().unwrap(), patches);
    let l = load(&data);
    assert_eq!(l.auto, ["glm-6"]);
    assert!(!l.last.as_ref().unwrap().ok);
    // Bothub не отвечает: в ошибке нет ключа (и в учёте на диске).
    let dead = Api { ctx: &ctx, base: base.clone(), client_key: None, management_key: Some("mk".into()) };
    f.config.lock().unwrap()[0]["base-url"] = json!(format!("http://127.0.0.1:1/{KEY}"));
    let r = sync(&dead, &data, &inputs, "manual", false).await;
    assert!(!r.ok);
    assert!(!serde_json::to_string(&r).unwrap().contains(KEY), "{r:?}");
    assert!(!std::fs::read_to_string(ledger_path(&data)).unwrap().contains(KEY));
}

#[tokio::test]
async fn sync_remembers_models_owner_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let (f, base) = fake(vec![pm("gpt-6-sol", Some("gpt-6-sol"))]).await;
    let api = Api { ctx: &ctx, base, client_key: None, management_key: Some("mk".into()) };
    let inputs = Inputs { catalog_url: None, relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] };
    let data = ctx.data_dir.clone();
    *f.upstream.lock().unwrap() = (200, strs(&["gpt-6-sol", "glm-5.3", "o3", "kimi-k3", "dall-e-4"]));
    let r = sync(&api, &data, &inputs, "start", false).await;
    let mut added = r.added.clone();
    added.sort();
    assert_eq!(added, ["glm-5.3", "kimi-k3", "o3"], "{r:?}");

    // Владелец удалил o3 руками.
    f.config.lock().unwrap()[0]["models"] = json!([{"name": "gpt-6-sol", "alias": "gpt-6-sol"}, {"name": "glm-5.3", "alias": "glm-5.3"}, {"name": "kimi-k3", "alias": "kimi-k3"}]);
    let patches = *f.patches.lock().unwrap();
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(r.ok && r.added.is_empty() && r.removed.is_empty(), "{r:?}");
    assert_eq!(r.rejected, ["o3"]);
    assert_eq!(*f.patches.lock().unwrap(), patches, "o3 не вернулась");
    let l = load(&data);
    assert_eq!(l.rejected, ["o3"]);
    assert!(!l.auto.contains(&"o3".to_string()));
    assert!(std::fs::read_to_string(ledger_path(&data)).unwrap().contains("\"rejected\""));
    sync(&api, &data, &inputs, "schedule", false).await;
    assert!(!names(&provider_models(&f)).contains(&"o3"));
}

#[tokio::test]
async fn sync_without_provider_or_key_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let (f, base) = fake(vec![]).await;
    let api = Api { ctx: &ctx, base, client_key: None, management_key: Some("mk".into()) };
    let inputs = Inputs { catalog_url: None, relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] };
    f.config.lock().unwrap()[0]["api-key-entries"] = json!([]);
    let r = sync(&api, &ctx.data_dir, &inputs, "manual", false).await;
    assert!(r.error.as_deref().unwrap().contains("ключа"), "{r:?}");
    f.config.lock().unwrap()[0]["name"] = json!("other");
    let r = sync(&api, &ctx.data_dir, &inputs, "manual", false).await;
    assert!(r.error.as_deref().unwrap().contains("нет провайдера"), "{r:?}");
    assert_eq!(*f.patches.lock().unwrap(), 0);
}

#[tokio::test]
async fn sync_keeps_images_separately_with_flag() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    // gpt-image-2.5 дописали до этой сборки (alias = имени, есть в каталоге) — станет своей.
    let manual = vec![pm("gpt-6-sol", Some("gpt-6-sol")), ProviderModel { image: Some(true), ..pm("dall-e-5", Some("my-dall")) }, img("gpt-image-2.5")];
    let (f, base) = fake(manual.clone()).await;
    let api = Api { ctx: &ctx, base: base.clone(), client_key: None, management_key: Some("mk".into()) };
    let inputs = Inputs { catalog_url: Some(format!("{base}/api/v2/model/list")), relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] };
    let data = ctx.data_dir.clone();
    let (ids, cat) = snapshot();
    *f.upstream.lock().unwrap() = (200, ids);
    *f.catalog.lock().unwrap() = (200, cat);

    let r = sync(&api, &data, &inputs, "manual", true).await;
    assert!(r.ok, "{r:?}");
    assert_eq!((r.total, r.limit), (50, 50), "лимит чата: картинки его не тратят");
    assert!(r.added.iter().all(|m| m.starts_with("series")), "в чат только модели чата: {:?}", r.added);
    assert_eq!(r.images.before, ["dall-e-5", "gpt-image-2.5"]);
    assert_eq!((r.images.upstream, r.images.added.len(), r.images.total, r.images.limit), (21, 20, 22, IMAGE_LIMIT));
    assert!(r.images.added.contains(&"gpt-image-1-mini".to_string()) && r.images.added.contains(&"recraft-v3".to_string()));
    assert!(!r.images.added.iter().any(|m| m.contains("video") || m.contains("veo") || m.contains("seedance")));
    assert_eq!(*f.patches.lock().unwrap(), 0, "пробный прогон ничего не пишет");

    let r = sync(&api, &data, &inputs, "start", false).await;
    assert!(r.ok, "{r:?}");
    let models = provider_models(&f);
    assert_eq!(models.iter().filter(|m| !m.is_image()).count(), 50);
    let images: Vec<&ProviderModel> = models.iter().filter(|m| m.is_image()).collect();
    assert_eq!(images.len(), 22);
    assert!(models.contains(&manual[0]) && models.contains(&manual[1]), "ручные (и alias) на месте");
    assert_eq!(f.config.lock().unwrap()[0]["models"].as_array().unwrap().iter().filter(|m| m["image"] == json!(true)).count(), 22, "в CLIProxy ушёл image: true");
    let l = load(&data);
    assert_eq!(l.image_auto.len(), 21);
    assert!(l.image_synced && l.image_auto.contains(&"gpt-image-2.5".to_string()) && !l.image_auto.contains(&"dall-e-5".to_string()));
    assert!(!l.auto.iter().any(|m| l.image_auto.contains(m)));
    // Повтор — без записи; каталог недоступен — картинки не меняются, чат по именам.
    let patches = *f.patches.lock().unwrap();
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(r.ok && r.images.added.is_empty() && r.images.removed.is_empty() && r.added.is_empty(), "{r:?}");
    *f.catalog.lock().unwrap() = (500, json!({}));
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(r.ok && r.images.error.as_deref().unwrap().contains("500") && r.images.removed.is_empty(), "{r:?}");
    assert_eq!(*f.patches.lock().unwrap(), patches);
    assert_eq!(load(&data).image_auto.len(), 21);
    assert!(!serde_json::to_string(&r).unwrap().contains(KEY));
    assert!(!std::fs::read_to_string(ledger_path(&data)).unwrap().contains(KEY));
}

/// Прежняя сборка панели стёрла `image: true`: модели изображений по каталогу получают флаг
/// обратно, не занимают лимит чата и не встают в список второй раз.
#[tokio::test]
async fn sync_restores_lost_image_flag() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let manual = vec![pm("gpt-6-sol", Some("gpt-6-sol")), pm("gpt-image-1-mini", Some("gpt-image-1-mini")), pm("seedream-4.5", None), pm("recraft-v3", Some("my-recraft"))];
    let (f, base) = fake(manual.clone()).await;
    let api = Api { ctx: &ctx, base: base.clone(), client_key: None, management_key: Some("mk".into()) };
    let inputs = Inputs { catalog_url: Some(format!("{base}/api/v2/model/list")), relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] };
    let data = ctx.data_dir.clone();
    let (ids, cat) = snapshot();
    *f.upstream.lock().unwrap() = (200, ids);
    *f.catalog.lock().unwrap() = (200, cat);

    let r = sync(&api, &data, &inputs, "start", false).await;
    assert!(r.ok, "{r:?}");
    assert_eq!(r.images.flagged, ["gpt-image-1-mini", "seedream-4.5"], "alias под другим именем — ручная модель, не трогается");
    assert!(!r.images.added.contains(&"gpt-image-1-mini".to_string()));
    let models = provider_models(&f);
    let mut names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), models.len(), "без повторов");
    assert!(models.contains(&ProviderModel { image: Some(true), ..pm("seedream-4.5", None) }));
    assert!(models.contains(&manual[0]) && models.contains(&manual[3]));
    assert_eq!(models.iter().filter(|m| !m.is_image()).count(), 50, "лимит чата 50 — без картинок");
    assert_eq!(models.iter().filter(|m| m.is_image()).count(), 20, "recraft-v3 уже есть ручной записью");
    let l = load(&data);
    assert!(l.image_auto.contains(&"gpt-image-1-mini".to_string()) && l.image_auto.contains(&"seedream-4.5".to_string()));
    let r = sync(&api, &data, &inputs, "schedule", false).await;
    assert!(r.ok && r.images.flagged.is_empty() && r.images.added.is_empty() && r.added.is_empty(), "{r:?}");
}

/// Провайдер без префикса, заведённый прежней сборкой: модели шли голыми и сливались с
/// учётками. Сверка возвращает префикс; до неё модели всё равно в группе Bothub (`owned_by`).
#[tokio::test]
async fn sync_restores_missing_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = test_ctx(dir.path());
    let (bh, bh_base) = fake(vec![]).await;
    *bh.upstream.lock().unwrap() = (200, bothub_ids());
    let old = json!([{ "name": "bothub", "base-url": format!("{bh_base}/v1"), "prefix": "", "api-key-entries": [{ "api-key": KEY }], "models": [{ "name": "deepseek-v4", "alias": "deepseek-v4" }] }]);
    let (cpx, cpx_base) = fake_cliproxy(old).await;
    let before = panel_list(&cpx_base).await;
    assert_eq!(by_suffix(&before, "deepseek-v4"), [("deepseek-v4", "bothub")], "owned_by: bothub — подпись Bothub и без префикса");

    let api = Api { ctx: &ctx, base: cpx_base.clone(), client_key: None, management_key: Some("mk".into()) };
    let r = sync(&api, &ctx.data_dir, &no_catalog(), "start", false).await;
    assert!(r.ok && r.prefix_fixed, "{r:?}");
    assert_eq!(cpx.lock().unwrap()[0]["prefix"], "bothub");
    let after = panel_list(&cpx_base).await;
    assert!(after.iter().filter(|m| m.owned_by.as_deref() == Some("bothub")).all(|m| m.id.starts_with("bothub/") && m.provider == "bothub"));
    assert_eq!(by_suffix(&after, "gpt-5.5"), [("gpt-5.5", "openai"), ("bothub/gpt-5.5", "bothub")]);
    let r = sync(&api, &ctx.data_dir, &no_catalog(), "schedule", false).await;
    assert!(r.ok && !r.prefix_fixed, "второй раз чинить нечего: {r:?}");
}
