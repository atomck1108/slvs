use super::*;

#[test]
fn plan_adds_fresh_replaces_own_and_keeps_manual() {
    let current = vec![
        pm("claude-haiku-5.5", Some("claude-haiku-5.5")), // ручная слабая — остаётся
        pm("gpt-6-sol", Some("gpt-6-sol")),               // ручная, устарела (есть 6.2) — остаётся
        pm("gpt-5.5", Some("gpt-5.5")),                   // ручная старая — остаётся
        pm("grok-4.6", Some("grok-4.6")),                 // своя, вытеснена grok-4.8
        pm("glm-5.2", Some("glm-5.2")),                   // своя, но в цепочке запасных
        pm("kimi-k3", Some("my-kimi")),                   // своя, но владелец задал alias
    ];
    let auto = strs(&["grok-4.6", "glm-5.2", "kimi-k3", "deleted-by-owner"]);
    let upstream = strs(&[
        "claude-opus-5.5", "claude-haiku-5.5", "gpt-6-sol", "gpt-6.2-sol", "gpt-6.2-sol-mini", "grok-4.8", "grok-4.7", "grok-4.6", "glm-5.3", "glm-5.2",
        "kimi-k3", "kimi-k2", "text-embedding-4", "llama-4-8b",
    ]);
    let pinned = strs(&["bothub/glm-5.2", "cursor/grok-4.6"]);
    let p = plan(&current, &auto, &[], &upstream, &HashMap::new(), &pinned, BOTHUB);
    assert_eq!(p.removed, ["grok-4.6"]);
    assert_eq!(names(&p.models)[..5], ["claude-haiku-5.5", "gpt-6-sol", "gpt-5.5", "glm-5.2", "kimi-k3"]);
    assert_eq!(p.models[4], pm("kimi-k3", Some("my-kimi")), "alias владельца не меняется");
    let mut added = p.added.clone();
    added.sort();
    assert_eq!(added, ["claude-opus-5.5", "glm-5.3", "gpt-6.2-sol", "grok-4.8"]);
    assert!(p.models.iter().filter(|m| p.added.contains(&m.name)).all(|m| m.alias.as_deref() == Some(m.name.as_str())));
    // Учёт: свои (включая закреплённую) и новые; модель с alias и удалённая владельцем уходят из учёта.
    let mut own = p.auto.clone();
    own.sort();
    assert_eq!(own, ["claude-opus-5.5", "glm-5.2", "glm-5.3", "gpt-6.2-sol", "grok-4.8"]);
    assert_eq!(p.stale_manual, ["claude-haiku-5.5", "gpt-6-sol", "gpt-5.5"]);
    assert!(p.over_limit.is_empty());
    assert_eq!(p.rejected, ["deleted-by-owner"], "удалённая владельцем — в отклонённых");
    // Повтор с новым учётом — ничего не меняется.
    let again = plan(&p.models, &p.auto, &p.rejected, &upstream, &HashMap::new(), &pinned, BOTHUB);
    assert!(again.added.is_empty() && again.removed.is_empty(), "{again:?}");
    assert_eq!(again.models, p.models);
}

#[test]
fn plan_respects_limit_with_manual_models() {
    let current: Vec<ProviderModel> = (0..40).map(|i| pm(&format!("manual{i}-1"), Some(&format!("manual{i}-1")))).collect();
    let upstream: Vec<String> = (0..30).map(|i| format!("fresh{}x-2", char::from(b'a' + i as u8))).collect();
    let p = plan(&current, &[], &[], &upstream, &HashMap::new(), &[], BOTHUB);
    assert_eq!(p.models.len(), 50);
    assert_eq!(p.added.len(), 10);
    assert_eq!(p.over_limit.len(), 20);
    assert_eq!(names(&p.models)[..40], names(&current)[..]);
    // Ручных больше лимита — не удаляются, новых нет.
    let many: Vec<ProviderModel> = (0..55).map(|i| pm(&format!("m{i}-1"), None)).collect();
    let p = plan(&many, &[], &[], &upstream, &HashMap::new(), &[], BOTHUB);
    assert_eq!(p.models, many);
    assert!(p.added.is_empty() && p.removed.is_empty());
}

#[test]
fn plan_takes_freshness_from_created_and_skips_variants() {
    // У Bothub grok-4.20 вышла раньше 4.3–4.7: это 4.2, а не 4.20; ручная grok-4.7 не устарела.
    let current = vec![pm("grok-4.7", Some("grok-4.7")), pm("hy4", Some("hy4"))];
    let upstream = strs(&["grok-4.20", "grok-4.20-multi-agent", "grok-4.3", "grok-4.6", "grok-4.7", "hy4", "hy4-preview", "nemotron-3.5-lightning", "gpt-6-luna:batch", "gpt-6-luna"]);
    let created: HashMap<String, i64> =
        [("grok-4.20", 100), ("grok-4.20-multi-agent", 100), ("grok-4.3", 200), ("grok-4.6", 300), ("grok-4.7", 400), ("hy4", 500), ("hy4-preview", 450), ("gpt-6-luna", 10), ("gpt-6-luna:batch", 10)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
    let p = plan(&current, &[], &[], &upstream, &created, &[], BOTHUB);
    assert_eq!(p.added, ["gpt-6-luna"]);
    assert!(p.stale_manual.is_empty(), "{:?}", p.stale_manual);
    // По `created` свежесть видна, даже если номер больше: новая модель серии с номером меньше.
    let created: HashMap<String, i64> = [("grok-4.20", 900), ("grok-4.7", 400)].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let p = plan(&current, &[], &[], &strs(&["grok-4.20", "grok-4.7", "hy4", "a-1", "b-1", "c-1"]), &created, &[], BOTHUB);
    assert_eq!(p.added, ["grok-4.20", "a-1", "b-1", "c-1"]);
    assert_eq!(p.stale_manual, ["grok-4.7"]);
}

#[test]
fn upstream_reads_created() {
    let v = serde_json::json!({"data": [{"id": "grok-4.7", "created": 1790010020}, {"id": "x-1"}, {"id": "y-1", "created": 0}]});
    let u = parse_upstream(&v);
    assert_eq!(u.ids, ["grok-4.7", "x-1", "y-1"]);
    assert_eq!(u.created.len(), 1);
    assert_eq!(u.created["grok-4.7"], 1790010020);
}

#[test]
fn models_url_skips_own_relay() {
    assert_eq!(models_url("http://127.0.0.1:4317/relay/bothub/v1", "https://up/v1/"), "https://up/v1/models");
    assert_eq!(models_url("https://bothub.example/v1/", "https://up/v1"), "https://bothub.example/v1/models");
}

#[test]
fn plan_never_returns_models_owner_deleted() {
    let upstream = strs(&["glm-5.3", "gpt-6.2-sol", "o3", "mistral-saba", "grok-4.8"]);
    let current = vec![pm("gpt-6-sol", Some("gpt-6-sol")), pm("glm-5.3", Some("glm-5.3")), pm("grok-4.8", Some("grok-4.8"))];
    // o3 и mistral-saba добавила панель, владелец их удалил.
    let auto = strs(&["glm-5.3", "o3", "mistral-saba", "grok-4.8"]);
    let p = plan(&current, &auto, &["old-one".into()], &upstream, &HashMap::new(), &[], BOTHUB);
    assert_eq!(p.rejected, ["old-one", "o3", "mistral-saba"]);
    assert_eq!(p.added, ["gpt-6.2-sol"], "{p:?}");
    assert!(!p.over_limit.iter().any(|m| m == "o3" || m == "mistral-saba"));
    assert_eq!(p.auto, ["glm-5.3", "grok-4.8", "gpt-6.2-sol"]);
    // Следующая сверка тоже не возвращает.
    let again = plan(&p.models, &p.auto, &p.rejected, &upstream, &HashMap::new(), &[], BOTHUB);
    assert!(again.added.is_empty() && again.removed.is_empty(), "{again:?}");
    assert_eq!(again.rejected, p.rejected);
    // Владелец вернул o3 сам — она ручная: остаётся и не удаляется.
    let mut back = p.models.clone();
    back.push(pm("o3", Some("o3")));
    let p = plan(&back, &p.auto, &p.rejected, &upstream, &HashMap::new(), &[], BOTHUB);
    assert!(p.removed.is_empty() && p.models.iter().any(|m| m.name == "o3"), "{p:?}");
    // Пустой список провайдера — скорее сбой чтения: в отклонённые никого.
    let p = plan(&[], &strs(&["glm-5.3"]), &[], &upstream, &HashMap::new(), &[], BOTHUB);
    assert!(p.rejected.is_empty());
}

#[test]
fn catalog_features_decide_kind() {
    assert_eq!(kind_of(&feats(&["TEXT_TO_IMAGE", "IMAGE_TO_IMAGE", "TEXT_TO_IMAGE_LLM"])), Kind::Image);
    assert_eq!(kind_of(&feats(&["TEXT_TO_TEXT", "DOCUMENT_TO_TEXT", "TEXT_TO_IMAGE", "IMAGE_TO_IMAGE"])), Kind::Image, "recraft-v3: и текст, и картинки");
    assert_eq!(kind_of(&feats(&["TEXT_TO_IMAGE", "IMAGE_TO_IMAGE", "IMAGE_REQUIRED"])), Kind::Other, "без картинки на входе не рисует");
    assert_eq!(kind_of(&feats(&["TEXT_TO_VIDEO", "IMAGE_TO_VIDEO"])), Kind::Other);
    assert_eq!(kind_of(&feats(&["TEXT_TO_IMAGE", "TEXT_TO_VIDEO"])), Kind::Other);
    assert_eq!(kind_of(&feats(&["TEXT_TO_TEXT", "TOOLS", "REASONING"])), Kind::Chat);
    assert_eq!(kind_of(&feats(&["EMBEDDING"])), Kind::Other);
    assert_eq!(kind_of(&feats(&["TEXT_TO_AUDIO"])), Kind::Other);
    // Модели вложены в группы; ответ — массив или `{data: [...]}`.
    let v = json!([
        {"id": "gpt-image", "features": ["TEXT_TO_IMAGE", "TEXT_TO_TEXT"], "children": [
            {"id": "gpt-image-2.5", "features": ["TEXT_TO_IMAGE", "IMAGE_TO_IMAGE"]},
            {"id": "gpt-image-1-mini", "features": ["TEXT_TO_IMAGE"]}
        ]},
        {"id": "gpt", "features": ["TEXT_TO_TEXT"], "children": [{"id": "gpt-6.2", "features": ["TEXT_TO_TEXT", "TOOLS"]}]},
        {"id": "veo-3.1", "features": ["TEXT_TO_VIDEO"]},
        {"id": "no-features"}
    ]);
    let c = parse_catalog(&v);
    assert_eq!(c.get("gpt-image-2.5"), Some(&Kind::Image));
    assert_eq!(c.get("gpt-image-1-mini"), Some(&Kind::Image));
    assert_eq!(c.get("gpt-6.2"), Some(&Kind::Chat));
    assert_eq!(c.get("veo-3.1"), Some(&Kind::Other));
    assert_eq!(c.get("no-features"), None);
    assert_eq!(parse_catalog(&json!({ "data": v })), c);
}

#[test]
fn image_plan_adds_with_flag_and_keeps_manual() {
    let current = vec![
        img("gpt-image-1"),                                                   // своя, Bothub её больше не отдаёт
        img("seedream-4.5"),                                                  // своя, на месте
        ProviderModel { image: Some(true), ..pm("my-flux", Some("flux")) }, // ручная с alias
        img("gemini-3-pro-image"),                                            // ручная (нет в учёте)
    ];
    let auto = strs(&["gpt-image-1", "seedream-4.5", "deleted-by-owner"]);
    let upstream = strs(&["seedream-4.5", "gpt-image-2.5", "gpt-image-1-mini", "gemini-3.1-flash-lite-image", "qwen-image-3:free", "gemini-3-pro-image"]);
    let p = plan_images(&current, false, &auto, &[], Some(&upstream), &HashMap::new(), &[]);
    assert_eq!(p.removed, ["gpt-image-1"]);
    let mut added = p.added.clone();
    added.sort();
    assert_eq!(added, ["gemini-3.1-flash-lite-image", "gpt-image-1-mini", "gpt-image-2.5"], "mini/lite у картинок не отсекаются, :free — да");
    assert!(p.models.iter().all(ProviderModel::is_image));
    assert!(p.models.iter().filter(|m| p.added.contains(&m.name)).all(|m| m.alias.as_deref() == Some(m.name.as_str())));
    assert_eq!(p.models[1], current[2], "ручная с alias не меняется");
    assert_eq!(p.rejected, ["deleted-by-owner"]);
    // Повтор — без изменений.
    let again = plan_images(&p.models, false, &p.auto, &p.rejected, Some(&upstream), &HashMap::new(), &[]);
    assert!(again.added.is_empty() && again.removed.is_empty(), "{again:?}");
    // Закреплённая своя модель остаётся, даже если Bothub её не отдал.
    let p = plan_images(&current, false, &auto, &[], Some(&upstream), &HashMap::new(), &strs(&["bothub/gpt-image-1"]));
    assert!(p.removed.is_empty(), "{p:?}");
    // Каталога нет — ничего не меняется.
    let p = plan_images(&current, false, &auto, &strs(&["x"]), None, &HashMap::new(), &[]);
    assert_eq!((p.models, p.auto, p.rejected), (current.clone(), auto.clone(), strs(&["x"])));
}

#[test]
fn image_plan_has_own_limit_and_newest_first() {
    let upstream: Vec<String> = (0..40).map(|i| format!("img-{i}")).collect();
    let created: HashMap<String, i64> = (0..40).map(|i| (format!("img-{i}"), i as i64)).collect();
    let p = plan_images(&[img("manual-image")], false, &[], &[], Some(&upstream), &created, &[]);
    assert_eq!(p.models.len(), IMAGE_LIMIT);
    assert_eq!(p.added.len(), IMAGE_LIMIT - 1);
    assert_eq!(p.added[0], "img-39", "новые первыми");
    assert_eq!(p.over_limit.len(), 40 - (IMAGE_LIMIT - 1));
    assert_eq!(p.models[0].name, "manual-image");
}
