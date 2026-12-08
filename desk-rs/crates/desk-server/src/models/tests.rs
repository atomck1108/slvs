use super::client::{fallback, image_ids};
use super::name::{parse_name, version};
use super::*;
use crate::config::ModelOption;
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

#[test]
fn open_models_for_cheap_chat() {
    let ids: Vec<String> = [
        "claude-sonnet-5-5",
        "gpt-6.2",
        "bothub/deepseek-v4-pro",
        "bothub/qwen3-235b-a22b",
        "gemini-3-flash",
        "bothub/glm-4.5-air",
        "bothub/gpt-oss-120b",
        "meta-llama/llama-3.3-8b-instruct",
        "bothub/qwen3-embedding-8b",
        "kimi-k2",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        pick_open(&ids),
        ["bothub/glm-4.5-air", "meta-llama/llama-3.3-8b-instruct", "bothub/deepseek-v4-pro", "bothub/qwen3-235b-a22b", "bothub/gpt-oss-120b", "kimi-k2"],
        "закрытые и эмбеддинги — нет, маленькие открытые — первыми"
    );
    assert_eq!(open_chat("Qwen3-30B-A3B"), Some(true));
    assert_eq!(open_chat("gpt-5.4-mini"), None);
}

#[test]
fn agent_label_by_family() {
    assert_eq!(agent_label(None), "Claude");
    assert_eq!(agent_label(Some("opus")), "Claude");
    assert_eq!(agent_label(Some("claude-opus-5")), "Claude");
    assert_eq!(agent_label(Some("bothub/deepseek-v4")), "Bothub");
    assert_eq!(agent_label(Some("gpt-5-codex")), "OpenAI");
    assert_eq!(agent_label(Some("gemini-3-pro")), "Gemini");
    assert_eq!(agent_label(Some("deepseek-v4")), "Агент");
    assert_eq!(agent_label(Some("bothub/claude-sonnet-4-5")), "Claude · Bothub");
    assert_eq!(agent_label(Some("cursor/claude-4.5-sonnet")), "Claude · Cursor");
    assert_eq!(agent_label(Some("cursor/gpt-5")), "OpenAI · Cursor");
}

#[test]
fn subscription_is_route_not_family() {
    for m in [None, Some("claude-sonnet-4-5"), Some("claude-fable-5-2"), Some("opus"), Some("sonnet"), Some("default"), Some("opusplan")] {
        assert!(is_claude_subscription(m), "{m:?}");
    }
    for m in ["bothub/claude-sonnet-4-5", "cursor/claude-4.5-sonnet", "anthropic/claude-sonnet-4.5", "gpt-5", "bothub/deepseek-v4"] {
        assert!(!is_claude_subscription(Some(m)), "{m}");
    }
    assert_eq!(family_of("bothub/claude-sonnet-4-5"), "claude");
    assert_eq!(family_of("cursor/gpt-5"), "openai");
    assert_eq!(route_of("bothub/claude-sonnet-4-5"), Some("bothub"));
    assert_eq!(route_of("anthropic/claude-sonnet-4.5"), None);
}


#[test]
fn parses_openai_shape() {
    let v = json!({"object": "list", "data": [
        {"id": "gpt-5", "object": "model", "created": 1, "owned_by": "openai"},
        {"id": "claude-sonnet-4-5", "object": "model", "owned_by": "anthropic"},
        {"id": "gpt-5", "object": "model", "owned_by": "openai"},
        {"object": "model"}
    ]});
    let m = parse_models(&v);
    assert_eq!(m.len(), 2);
    assert_eq!(m[0], RawModel { id: "gpt-5".into(), display_name: None, owned_by: Some("openai".into()) });
}

#[test]
fn parses_anthropic_and_other_shapes() {
    let v = json!({"data": [{"type": "model", "id": "claude-opus-4-1", "display_name": "Claude Opus 4.1", "created_at": "x"}], "has_more": false});
    assert_eq!(parse_models(&v)[0].display_name.as_deref(), Some("Claude Opus 4.1"));
    let v = json!({"models": [{"id": "gemini-2.5-pro", "display_name": "Gemini 2.5 Pro", "type": "gemini", "owned_by": "google"}]});
    assert_eq!(parse_models(&v)[0].owned_by.as_deref(), Some("google"));
    let v = json!({"models": [{"name": "models/gemini-2.5-flash", "displayName": "Flash"}]});
    assert_eq!(parse_models(&v)[0].id, "gemini-2.5-flash");
    assert_eq!(parse_models(&json!(["a", "", "a"])).len(), 1);
    assert!(parse_models(&json!({"error": "x"})).is_empty());
    assert!(parse_models(&json!(null)).is_empty());
}

#[test]
fn providers() {
    assert_eq!(provider_of("claude-sonnet-4-5", Some("antigravity"), None), "claude");
    assert_eq!(provider_of("gpt-5-codex", None, None), "openai");
    assert_eq!(provider_of("o3", None, None), "openai");
    assert_eq!(provider_of("gemini-2.5-pro", Some("antigravity"), None), "gemini");
    assert_eq!(provider_of("qwen3-coder-plus", None, None), "qwen");
    assert_eq!(provider_of("vendor/grok-4", None, None), "grok");
    assert_eq!(provider_of("mystery", Some("OpenAI"), None), "openai");
    assert_eq!(provider_of("mystery", Some("iflow"), Some("gemini-cli")), "gemini");
    assert_eq!(provider_of("mystery", Some("iflow"), None), "other");
    assert_eq!(provider_of("cursor/gpt-5", None, None), "cursor");
    assert_eq!(provider_of("cursor/claude-4-sonnet", Some("anthropic"), None), "cursor");
    assert_eq!(provider_of("bothub/deepseek-chat", None, None), "bothub");
    assert_eq!(provider_of("apikey-fan/claude-opus-5-5", Some("claude"), None), "apikey-fan");
    assert_eq!(provider_of("models/gemini-2.5-pro", None, None), "gemini");
}

/// Ключ APIKeyFan — отдельный маршрут, хотя заведён учёткой внутри провайдера `claude`: сессия
/// подписки (`claude-opus-5-5`) и её ключ (`apikey-fan/claude-opus-5-5`) не путаются.
#[test]
fn apikey_fan_is_its_own_route() {
    assert_eq!(route_of("apikey-fan/claude-opus-5-5"), Some("apikey-fan"));
    assert_eq!(route_of("apikey-fan/claude-sonnet-5-5"), Some("apikey-fan"));
    assert_eq!(route_of("claude-opus-5-5"), None);
    assert_eq!(family_of("apikey-fan/claude-opus-5-5"), "claude");
    assert!(!is_claude_subscription(Some("apikey-fan/claude-opus-5-5")));
    // Подпись для шапки: семейство и маршрут, как у BotHub и Cursor.
    assert_eq!(agent_label(Some("apikey-fan/claude-opus-5-5")), "Claude · APIKey Fan");
}

#[test]
fn merges_accounts_and_config_without_aliases() {
    let proxy = parse_models(&json!({"data": [
        {"id": "gpt-5", "owned_by": "openai"},
        {"id": "claude-sonnet-4-5", "owned_by": "anthropic"}
    ]}));
    let file = |name: &str, provider: &str, disabled: bool| AuthFile {
        name: Some(name.into()),
        provider: Some(provider.into()),
        email: Some(format!("{name}@x")),
        disabled: Some(disabled),
        ..AuthFile::default()
    };
    let accounts = vec![
        (file("codex", "codex", true), parse_models(&json!({"models": [{"id": "gpt-5"}]}))),
        (file("gem", "gemini-cli", false), parse_models(&json!({"models": [{"id": "gemini-2.5-pro", "display_name": "Gemini 2.5 Pro"}]}))),
        (file("claude", "claude", false), parse_models(&json!({"models": [{"id": "claude-sonnet-4-5"}]}))),
        (file("claude2", "claude", true), parse_models(&json!({"models": [{"id": "claude-sonnet-4-5"}]}))),
    ];
    let extra = vec![ModelOption { id: "gpt-5".into(), label: Some("GPT-5 (конфиг)".into()) }, ModelOption { id: "my-model".into(), label: None }];
    let m = merge(&proxy, &accounts, &extra);
    let ids: Vec<&str> = m.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["claude-sonnet-4-5", "gpt-5", "gemini-2.5-pro", "my-model"]);
    let get = |id: &str| m.iter().find(|e| e.id == id).unwrap();
    // Единственная учётка Codex выключена.
    assert!(!get("gpt-5").available);
    assert_eq!(get("gpt-5").accounts, ["codex@x"]);
    assert_eq!(get("gpt-5").label.as_deref(), Some("GPT-5 (конфиг)"));
    assert!(get("claude-sonnet-4-5").available);
    assert_eq!(get("claude-sonnet-4-5").accounts, ["claude@x", "claude2@x"]);
    assert_eq!(get("gemini-2.5-pro").provider, "gemini");
    assert_eq!(get("gemini-2.5-pro").label.as_deref(), Some("Gemini 2.5 Pro"));
    assert_eq!(get("my-model").source, "config");
    assert_eq!(get("my-model").provider, "other");

    let fb = fallback(&extra, "нет".into());
    assert!(!fb.ok);
    let ids: Vec<&str> = fb.models.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["gpt-5", "my-model"], "CLIProxy лежит — без неработающих алиасов Claude");

    // Чистая установка: в CLIProxy нет учётки Claude — алиасов opus/sonnet/haiku нет.
    let clean = merge(&parse_models(&json!({"data": [{"id": "gpt-5", "owned_by": "openai"}]})), &[], &[]);
    assert_eq!(clean.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["gpt-5"]);
    assert!(clean.iter().all(|e| e.source != "alias"));
}

fn proxy_list(ids: &[&str]) -> Vec<ModelEntry> {
    let raw: Vec<RawModel> = ids.iter().map(|id| RawModel { id: id.to_string(), display_name: None, owned_by: None }).collect();
    merge(&raw, &[], &[])
}

fn cursor_ids(m: &[ModelEntry]) -> Vec<&str> {
    m.iter().filter(|e| e.id.starts_with("cursor/")).map(|e| e.id.as_str()).collect()
}

/// В списке выбора модели маршрут BotHub идёт раньше Cursor (решение владельца), внутри группы — по id.
#[test]
fn bothub_group_before_cursor() {
    let m = proxy_list(&["cursor/gpt-5", "bothub/gpt-5", "cursor/claude-5", "bothub/claude-5"]);
    let ids: Vec<&str> = m.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["bothub/claude-5", "bothub/gpt-5", "cursor/claude-5", "cursor/gpt-5"]);
}

#[test]
fn parses_cursor_names() {
    let n = parse_name("gpt-5.6-sol-xhigh-fast");
    assert_eq!((n.series.as_str(), n.generation.as_slice(), n.effort, n.fast, n.weak, n.small), ("gpt", &version("5.6")[..], 4, true, false, false));
    let n = parse_name("cursor-grok-4.6-high");
    assert_eq!((n.series.as_str(), n.generation.as_slice(), n.effort), ("grok", &version("4.6")[..], 3));
    let n = parse_name("gpt-5.5-extra-high");
    assert_eq!((n.generation.as_slice(), n.effort), (&version("5.5")[..], 4));
    assert_eq!(parse_name("kimi-k3-max").generation, [3]);
    assert_eq!(parse_name("kimi-k2.7-code").series, "kimi");
    assert_eq!(parse_name("muse-spark-1.3-minimal").series, "muse-spark");
    assert!(parse_name("muse-spark-1.3-minimal").weak && parse_name("gpt-5.5-none").weak && parse_name("grok-4.7-low-fast").weak);
    assert!(parse_name("gpt-5.4-mini-high").small && parse_name("gemini-3-flash").small && parse_name("deepseek-v41-flash-1017-max").small);
    let n = parse_name("composer-2.5");
    assert_eq!((n.series.as_str(), n.generation.as_slice(), n.effort, n.weak), ("composer", &version("2.5")[..], 2, false));
}

#[test]
fn parses_bothub_style_names() {
    let n = parse_name("qwen3.8-max-prime");
    assert_eq!((n.series.as_str(), n.generation.as_slice(), n.small), ("qwen", &version("3.8")[..], false));
    assert_eq!((parse_name("hy4").series.as_str(), parse_name("hy4").generation), ("hy", vec![4]));
    assert_eq!(parse_name("claude-opus-5.5").series, "claude-opus");
    for small in ["glm-5.3-flashx", "llama-3.3-8b-instruct", "qwen3-30b-a3b", "glm-4.5-air", "gemma-3-1.5b", "claude-haiku-5.5", "x_tiny_2"] {
        assert!(parse_name(small).small, "{small}");
    }
    for big in ["minimax-m3.1", "repair-2", "qwen3.8-2.4t-a95b", "gpt-oss-120b", "fair-4", "mistral-large-4-0"] {
        assert!(!parse_name(big).small, "{big}");
    }
    for odd in ["text-embedding-3-large", "gpt-image-2", "tts-1-hd", "whisper-1", "dall-e-3", "gpt-4o-realtime-preview", "veo-3"] {
        assert!(parse_name(odd).not_chat, "{odd}");
    }
    assert!(!parse_name("gpt-6.1-sol-pro").not_chat);
    assert_eq!(parse_name("deepseek-v4-pro-0813").undated.as_deref(), Some("deepseek-v4-pro"));
    assert_eq!(parse_name("gpt-4-0613-high").undated.as_deref(), Some("gpt-4-high"));
    assert_eq!(parse_name("deepseek-v4-pro").undated, None);
    // Дата — не поколение; метки и хвосты пути — не имя.
    let n = parse_name("mistral-large-2512");
    assert_eq!((n.series.as_str(), n.generation.len()), ("mistral-large", 0));
    assert_eq!(parse_name("qwen3-235b-a22b-fp8/latest").series, "qwen");
    assert_eq!(parse_name("openai/gpt-6.2").generation, version("6.2"));
    // Дробная часть — десятичная: 4.20 — это 4.2, старше 4.3 и 4.7.
    assert!(version("4.20") == version("4.2") && version("4.20") < version("4.3") && version("4.3") < version("4.7"));
    assert!(version("5") < version("5.1") && version("6") > version("5.9") && version("1.05") < version("1.1"));
    assert!(parse_name("nemotron-3.5-lightning").small && parse_name("mistral-nemo").small);
    assert_eq!(parse_name("nemotron-3.5-lightning:free").tag, Some(("nemotron-3.5-lightning".into(), "free".into())));
    for odd in ["all-minilm-l12-v2", "bge-m3", "multilingual-e5-large", "gte-base", "eleven_multilingual_v2", "seedance-2.5", "wan-3.0", "bge-reranker-v2-m3"] {
        assert!(parse_name(odd).not_chat, "{odd}");
    }
}

#[test]
fn rule_drops_tag_twins_free_and_dated_series() {
    let all = ids(&["bothub/nemotron-3.5-super", "bothub/nemotron-3.5-super:free", "bothub/solo:free", "bothub/x-2:abc", "bothub/mistral-large-2512", "bothub/mistral-large-4-0"]);
    let s = select(&all, &HashMap::new(), BOTHUB, &[], &[]);
    let mut kept = s.kept.clone();
    kept.sort();
    assert_eq!(kept, ["bothub/mistral-large-4-0", "bothub/nemotron-3.5-super", "bothub/x-2:abc"]);
}

#[test]
fn rule_skips_variants_and_gives_major_series_room_first() {
    let all = ids(&[
        "bothub/grok-4.20-multi-agent",
        "bothub/hy4",
        "bothub/hy4-preview",
        "bothub/gemini-3.1-pro-preview",
        "bothub/gpt-6-luna:batch",
        "bothub/nemotron-3.5-lightning",
    ]);
    let mut kept = select(&all, &HashMap::new(), BOTHUB, &[], &[]).kept;
    kept.sort();
    assert_eq!(kept, ["bothub/gemini-3.1-pro-preview", "bothub/hy4"], "preview без двойника — остаётся");
    // Лимит: места сначала крупным сериям (qwen), потом редким (hy, nemotron, aion), даже если у
    // редкой серии вышло новое поколение закреплённой модели.
    let all = ids(&["bothub/hy3", "bothub/hy4", "bothub/nemotron-3.5", "bothub/aion-3.5", "bothub/qwen3.8-max", "bothub/deepseek-v4-pro"]);
    let s = select(&all, &HashMap::new(), Curation { limit: 3, ..BOTHUB }, &ids(&["bothub/hy3"]), &[]);
    assert_eq!(s.kept, ["bothub/hy3", "bothub/deepseek-v4-pro", "bothub/qwen3.8-max"]);
    assert_eq!(s.over_limit, ["bothub/hy4", "bothub/aion-3.5", "bothub/nemotron-3.5"]);
    // Подсерия со старой основной версией — старое поколение; более новая подсерия остаётся.
    let all = ids(&["bothub/deepseek-v4-pro", "bothub/deepseek-chat-v3.1", "bothub/deepseek-coder-v5", "bothub/gpt-6.2", "bothub/gpt-oss-120b"]);
    let mut kept = select(&all, &HashMap::new(), BOTHUB, &[], &[]).kept;
    kept.sort();
    assert_eq!(kept, ["bothub/deepseek-coder-v5", "bothub/deepseek-v4-pro", "bothub/gpt-6.2", "bothub/gpt-oss-120b"]);
    // Одно поколение, мест мало — сначала вышедшая позже.
    let all = ids(&["bothub/mistral-medium-3", "bothub/mistral-medium-3-5"]);
    let created: HashMap<String, i64> = [("bothub/mistral-medium-3".to_string(), 1), ("bothub/mistral-medium-3-5".to_string(), 2)].into();
    assert_eq!(select(&all, &created, Curation { limit: 1, ..BOTHUB }, &[], &[]).kept, ["bothub/mistral-medium-3-5"]);
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn bothub_rule_keeps_claude_and_sees_pinned_generations() {
    let all = ids(&[
        "bothub/claude-opus-5.5",
        "bothub/claude-opus-5",
        "bothub/claude-opus-4.1",
        "bothub/claude-haiku-5.5",
        "bothub/gpt-5.5",
        "bothub/gpt-6.2-sol",
        "bothub/text-embedding-3-large",
        "bothub/deepseek-v4-pro-0813",
        "bothub/deepseek-v4-pro",
        "cursor/gpt-6.2-sol",
    ]);
    // Вручную есть gpt-6.1: старая gpt-5.5 не добавляется, хоть в отборе gpt-моделей больше нет.
    let strong = ids(&["bothub/gpt-6.1-sol"]);
    let mut with_manual = all.clone();
    with_manual.push("bothub/gpt-6.1-sol".into());
    let s = select(&with_manual, &HashMap::new(), BOTHUB, &strong, &[]);
    // Сначала новое поколение закреплённой серии, потом известное семейство, потом прочие; у Bothub
    // один новейший номер — без claude-opus-5 и 4.1.
    assert_eq!(s.kept, ["bothub/gpt-6.1-sol", "bothub/gpt-6.2-sol", "bothub/claude-opus-5.5", "bothub/deepseek-v4-pro"]);
    assert!(s.over_limit.is_empty());
    // Cursor с тем же правилом: Claude убирается, чужой маршрут не смотрится.
    assert_eq!(select(&all, &HashMap::new(), CURSOR, &[], &[]).kept, ["cursor/gpt-6.2-sol"]);
    // Лимит: закреплённые занимают места, остальное — в `over_limit`.
    let s = select(&with_manual, &HashMap::new(), Curation { limit: 3, ..BOTHUB }, &strong, &[]);
    assert_eq!(s.kept.len(), 3);
    assert_eq!(s.kept.len() + s.over_limit.len(), 4);
    assert_eq!(s.over_limit, ["bothub/deepseek-v4-pro"], "прочие семейства — последними");
}

#[test]
fn cursor_list_drops_claude_weak_small_fast_and_old() {
    let m = proxy_list(&[
        "cursor/claude-4.5-sonnet",
        "cursor/claude-opus-5-5-thinking-high",
        "cursor/default",
        "cursor/gpt-5.6-sol-high",
        "cursor/gpt-5.6-sol-high-fast",
        "cursor/gpt-5.6-sol-low",
        "cursor/gpt-5.6-sol-none",
        "cursor/gpt-5.5-high",
        "cursor/gpt-5.4-high",
        "cursor/gpt-5.2",
        "cursor/gpt-5.4-mini-high",
        "cursor/gpt-6-turbo-only-fast",
        "cursor/grok-4.7-high",
        "cursor/cursor-grok-4.6-high",
        "cursor/cursor-grok-4.5-high",
        "cursor/gemini-4-argon-high",
        "cursor/gemini-3.1-pro",
        "cursor/gemini-3.8-flash-high",
        "cursor/muse-spark-1.3-minimal",
        "cursor/composer-2.5",
        "cursor/composer-2.5-fast",
    ]);
    let out = curate_cursor(m, &[], &[]);
    assert_eq!(
        cursor_ids(&out),
        [
            "cursor/composer-2.5",
            "cursor/cursor-grok-4.6-high",
            "cursor/gemini-4-argon-high",
            // У gpt 6 новее 5.x: от 5.x не остаётся ничего, у 6 только `-fast` без двойника.
            "cursor/gpt-6-turbo-only-fast",
            "cursor/grok-4.7-high",
        ]
    );
}

#[test]
fn cursor_list_is_capped_newest_and_strongest_first() {
    // 4 серии × 20 поколений × 3 уровня = 240 моделей.
    let mut ids: Vec<String> = Vec::new();
    for s in ["alpha", "beta", "gamma", "delta"] {
        for g in 1..=20 {
            for e in ["medium", "high", "max"] {
                ids.push(format!("cursor/{s}-1.{g:02}-{e}"));
            }
        }
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let out = curate_cursor(proxy_list(&refs), &[], &[]);
    // Старые поколения отсечены раньше лимита: по 2 поколения × 3 уровня на серию.
    assert_eq!(cursor_ids(&out).len(), 4 * 2 * 3);
    assert!(cursor_ids(&out).contains(&"cursor/alpha-1.19-medium") && !cursor_ids(&out).contains(&"cursor/alpha-1.18-max"));

    // Разных серий больше лимита: каждая серия по очереди, в серии — сильнейший уровень первым.
    let ids: Vec<String> = (0..30).flat_map(|i| ["high", "max"].map(|e| format!("cursor/s{}x-2-{e}", char::from(b'a' + (i % 26) as u8).to_string().repeat(1 + i / 26)))).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let out = curate_cursor(proxy_list(&refs), &[], &[]);
    let got = cursor_ids(&out);
    assert_eq!(got.len(), CURSOR_LIMIT);
    assert_eq!(got.iter().filter(|m| m.ends_with("-max")).count(), 30, "сначала по сильнейшей у каждой серии");
}

#[test]
fn pinned_models_survive_and_others_are_untouched() {
    let others = ["claude-opus-5-5", "bothub/claude-sonnet-5.5", "bothub/deepseek-v4-flash-low", "gpt-5.4-mini", "gemini-3-flash"];
    let mut all: Vec<&str> = others.to_vec();
    all.extend(["cursor/claude-4.5-sonnet", "cursor/claude-haiku-5-5-high", "cursor/cursor-grok-4.5-low", "cursor/grok-4.7-high", "cursor/gpt-5.4-mini-high"]);
    let m = proxy_list(&all);
    let before: Vec<String> = m.iter().filter(|e| !e.id.starts_with("cursor/")).map(|e| e.id.clone()).collect();
    let strong = vec!["cursor/claude-4.5-sonnet".to_string(), "cursor/cursor-grok-4.5-low".to_string()];
    // Последняя модель: спасает от слабых, но Claude через Cursor не возвращает.
    let soft = vec!["cursor/gpt-5.4-mini-high".to_string(), "cursor/claude-haiku-5-5-high".to_string()];
    let out = curate_cursor(m, &strong, &soft);
    let after: Vec<String> = out.iter().filter(|e| !e.id.starts_with("cursor/")).map(|e| e.id.clone()).collect();
    assert_eq!(before, after, "другие провайдеры без изменений");
    assert_eq!(before.len(), others.len());
    assert_eq!(cursor_ids(&out), ["cursor/claude-4.5-sonnet", "cursor/cursor-grok-4.5-low", "cursor/gpt-5.4-mini-high", "cursor/grok-4.7-high"]);
    // Закреплённые занимают места в лимите, но остаются, даже если их больше.
    let many: Vec<String> = (0..60).map(|i| format!("cursor/claude-x-{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).chain(["cursor/grok-4.7-high"]).collect();
    let out = curate_cursor(proxy_list(&refs), &many, &[]);
    assert_eq!(cursor_ids(&out).len(), 60);
    assert!(!cursor_ids(&out).contains(&"cursor/grok-4.7-high"));
}

/// Модели изображений (`image: true`) не попадают в список чата — ни с префиксом, ни без.
#[test]
fn image_models_left_out_of_chat_list() {
    let v = json!({"openai-compatibility": [{"name": "bothub", "base-url": "http://x", "prefix": "bothub", "models": [
        {"name": "gpt-image-2.5", "alias": "gpt-image-2.5", "image": true},
        {"name": "deepseek-v4", "alias": "deepseek-v4"},
        {"name": "seedream-4.5", "image": true},
    ]}]});
    let ids = image_ids(&v);
    let mut sorted: Vec<&str> = ids.iter().map(String::as_str).collect();
    sorted.sort();
    assert_eq!(sorted, ["bothub/gpt-image-2.5", "bothub/seedream-4.5", "gpt-image-2.5", "seedream-4.5"]);
    assert!(image_ids(&json!({})).is_empty());
}

/// Поддельный CLIProxy: `/v1/models` отдаёт текущий список.
async fn fake_proxy(ids: Arc<std::sync::Mutex<Vec<&'static str>>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(move || {
            let ids = ids.clone();
            async move {
                let data: Vec<Value> = ids.lock().unwrap().iter().map(|id| json!({ "id": id, "object": "model", "owned_by": "openai" })).collect();
                axum::Json(json!({ "object": "list", "data": data }))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

pub(crate) fn test_desk(tmp: &std::path::Path, base: &str) -> Arc<crate::Desk> {
    let mut env = crate::config::tests::fake_env(tmp);
    env.vars.insert("CLIPROXY_KEYS".into(), tmp.join("none.env").to_string_lossy().into_owned());
    env.vars.insert("CLIPROXY_CLIENT_KEY".into(), "sk-test".into());
    env.vars.insert("CLIPROXY_BASE_URL".into(), base.into());
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({})]), &env, tmp).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.into(), data_dir: tmp.join("data"), web_dist: tmp.join("dist") };
    crate::desk::Desk::new(paths, cfg, Arc::new(env))
}

/// После (пере)запуска CLIProxy список перечитывается мимо кэша (60 с), и фронт получает
/// `models-changed` — без перезагрузки страницы.
#[tokio::test]
async fn refresh_bypasses_cache_and_notifies_front() {
    let tmp = tempfile::tempdir().unwrap();
    let ids = Arc::new(std::sync::Mutex::new(vec!["gpt-5.5"]));
    let base = fake_proxy(ids.clone()).await;
    let desk = test_desk(tmp.path(), &base);
    let has = |info: &ModelsInfo, id: &str| info.models.iter().any(|m| m.id == id);
    assert!(has(&model_list(&desk, false).await.unwrap(), "gpt-5.5"));
    // Прокси перезапущен с новой учёткой: в кэше ещё старый список.
    ids.lock().unwrap().push("gemini-3-pro");
    assert!(!has(&model_list(&desk, false).await.unwrap(), "gemini-3-pro"), "кэш ещё не сброшен");
    let mut rx = desk.bus.subscribe();
    let got = refresh(&desk).await;
    assert!(got.iter().any(|id| id == "gemini-3-pro"), "{got:?}");
    assert_eq!(rx.try_recv().unwrap(), crate::types::DeskEvent::ModelsChanged);
    assert!(has(&model_list(&desk, false).await.unwrap(), "gemini-3-pro"), "кэш обновлён: фронт получит новый список");
}
