//! Слоты окружения под модель сессии (`model_env`): запуск, продолжение, заданное владельцем, смена на ходу.

mod common;

use common::*;
use desk_claude::model_env::{SLOT_VARS, SWITCH_NOTICE};
use desk_claude::{ChatItem, CreateSession};
use serde_json::{json, Value};

async fn spawn_env(env: &Env, model: Option<&str>, resume: Option<&str>) -> (String, Value) {
    let state = env
        .manager
        .create(CreateSession {
            project_id: "gearsmiths".into(),
            title: "Тест".into(),
            model: model.map(String::from),
            resume: resume.map(String::from),
            history: resume.map(|_| vec![]),
            ..Default::default()
        })
        .await
        .unwrap();
    let first = wait_log(&env.log, "argv", |v| v.get("argv").is_some()).await;
    (state.id, first["env"].clone())
}

fn session_log(env: &Env) -> String {
    let dir = env.data().join("logs").join("sessions");
    std::fs::read_dir(dir).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
}

#[tokio::test]
async fn subscription_model_gets_no_slots() {
    for model in [None, Some("opus"), Some("claude-sonnet-4-5")] {
        let env = Env::new();
        let (_, vars) = spawn_env(&env, model, None).await;
        for k in SLOT_VARS {
            assert_eq!(vars[k], Value::Null, "{model:?}: {k}");
        }
    }
}

#[tokio::test]
async fn other_models_get_slots_on_spawn_and_resume() {
    for (model, resume) in [
        ("bothub/claude-opus-5.5", None),
        ("cursor/gpt-5", None),
        ("gpt-5", None),
        ("gemini-3-pro", Some("275adeb5-1120-417d-9d3e-da4b2e5f217c")),
    ] {
        let env = Env::new();
        let (_, vars) = spawn_env(&env, Some(model), resume).await;
        for k in SLOT_VARS {
            assert_eq!(vars[k], json!(model), "{model}: {k}");
        }
        assert!(session_log(&env).contains("слоты модели"), "{model}: отметка в журнале");
    }
}

#[tokio::test]
async fn owner_env_is_kept() {
    let env = Env::with(vec![("ANTHROPIC_DEFAULT_HAIKU_MODEL".into(), "owner-haiku".into())]);
    let (_, vars) = spawn_env(&env, Some("gpt-5"), None).await;
    assert_eq!(vars["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "owner-haiku");
    assert_eq!(vars["CLAUDE_CODE_SUBAGENT_MODEL"], "gpt-5");
}

#[tokio::test]
async fn switch_across_subscription_shows_notice() {
    let env = Env::new();
    let (id, _) = spawn_env(&env, Some("gpt-5"), None).await;
    let mut rx = env.manager.subscribe_channel(&id).unwrap();
    // Внутри одной стороны — без строки.
    env.manager.set_model(&id, Some("bothub/deepseek-v4".into())).await.unwrap();
    // Алиас подписки слот процесса разрешил бы в gpt-5 — отказ, нужен перезапуск.
    assert!(env.manager.set_model(&id, Some("opus".into())).await.is_err());
    // На подписку полным id — строка в чате (ручная смена посреди сессии) и запись в журнале.
    env.manager.set_model(&id, Some("claude-opus-5-5".into())).await.unwrap();
    until_item(&mut rx, "строка о фоновых вызовах", |i| matches!(i, ChatItem::Notice { text, .. } if text == SWITCH_NOTICE)).await;
    assert!(session_log(&env).contains("границу подписки"));
    let notices = env.manager.get(&id).unwrap().items().into_iter().filter(|i| matches!(i, ChatItem::Notice { text, .. } if text == SWITCH_NOTICE)).count();
    assert_eq!(notices, 1);
    // Обратно на модель не из подписки: слоты процесса снова совпадают — строки нет.
    env.manager.set_model(&id, Some("gpt-5".into())).await.unwrap();
    let notices = env.manager.get(&id).unwrap().items().into_iter().filter(|i| matches!(i, ChatItem::Notice { text, .. } if text == SWITCH_NOTICE)).count();
    assert_eq!(notices, 1);
}
