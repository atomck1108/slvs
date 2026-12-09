//! Класс модели для промптов агента задачи: сильной модели — короткое описание среды, остальным —
//! прежние подробные правила (по Freehand, arXiv 2612.02442: сильные модели лучше и дешевле работают
//! с описанием, слабым подробные сценарии всё ещё помогают).
//!
//! Правило:
//! - `board.strongModels` в конфиге панели — префиксы id модели без учёта регистра, сравниваются с
//!   id целиком (по умолчанию [`DEFAULT_STRONG`]). Маршрутные id (`cursor/…`, `bothub/…`), модели
//!   запасных цепочек и дешёвые id CLIProxy сильными не считаются, пока их префикс не добавлен в
//!   список (например, `"bothub/claude-opus"`). Модель не выбрана — берётся `board.defaultModel`.
//! - `promptProfile` в записи проекта (`projects.json`, читается на лету): `auto` (по правилу выше,
//!   по умолчанию), `short` — всем моделям короткие, `full` — всем подробные.
//!
//! Системный промпт выбирается по модели, на которой запускается сессия; сообщение фазы и блок плана —
//! по текущей модели сессии (модель фазы, запасная).

use serde_json::Value;

use crate::Desk;

/// Сильные модели по умолчанию (префиксы id): подписка Claude Opus и Fable, алиасы CLI.
pub const DEFAULT_STRONG: [&str; 4] = ["claude-opus", "claude-fable", "opus", "fable"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Короткое описание среды.
    Short,
    /// Прежние подробные правила.
    Detailed,
}

/// `promptProfile` проекта.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    #[default]
    Auto,
    Short,
    Full,
}

impl Profile {
    pub fn parse(v: &Value) -> Profile {
        match v.as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("short") => Profile::Short,
            Some("full") => Profile::Full,
            _ => Profile::Auto,
        }
    }
}

/// `board.strongModels`: список строк; нет ключа — [`DEFAULT_STRONG`], пустой список — сильных нет.
pub fn parse_strong(v: &Value) -> Vec<String> {
    match v.as_array() {
        Some(a) => a.iter().filter_map(Value::as_str).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect(),
        None => DEFAULT_STRONG.iter().map(|s| s.to_string()).collect(),
    }
}

/// Класс модели по профилю проекта и списку сильных; `model` пустой — модель доски по умолчанию.
pub fn classify(profile: Profile, model: Option<&str>, default_model: &str, strong: &[String]) -> Tier {
    match profile {
        Profile::Short => return Tier::Short,
        Profile::Full => return Tier::Detailed,
        Profile::Auto => {}
    }
    let id = model.map(str::trim).filter(|m| !m.is_empty() && *m != "default").unwrap_or(default_model).to_ascii_lowercase();
    if strong.iter().any(|p| id.starts_with(p.as_str())) {
        Tier::Short
    } else {
        Tier::Detailed
    }
}

/// Класс модели `model` в проекте `pid` по настройкам панели и проекта.
pub fn for_model(desk: &Desk, pid: &str, model: Option<&str>) -> Tier {
    let profile = super::tuning::get(desk, pid).prompt_profile;
    let cfg = desk.config();
    classify(profile, model, &cfg.board.default_model, &cfg.board.strong_models)
}

/// Класс текущей модели агента задачи: модель живой сессии, иначе модель последнего запуска.
pub fn for_task(desk: &Desk, pid: &str, task_id: &str) -> Tier {
    let t = desk.board.task(pid, task_id).ok();
    let live = t.as_ref().and_then(|t| t.session_id.as_deref()).and_then(|s| desk.claude().session(s)).and_then(|s| s.model);
    let model = live.or_else(|| t.and_then(|t| t.sdk_model.or(t.launched_model)));
    for_model(desk, pid, model.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strong_prefixes_route_ids_and_profile() {
        let strong = parse_strong(&Value::Null);
        let c = |m: Option<&str>| classify(Profile::Auto, m, "opus", &strong);
        assert_eq!(c(Some("claude-opus-5-5")), Tier::Short);
        assert_eq!(c(Some("Claude-Fable-5-2[1m]")), Tier::Short);
        assert_eq!(c(None), Tier::Short, "без модели — модель доски по умолчанию (opus)");
        for weak in ["claude-sonnet-5-5", "claude-haiku-5-5", "cursor/claude-opus-5-5", "bothub/claude-sonnet-5.5", "gpt-5", "auto"] {
            assert_eq!(c(Some(weak)), Tier::Detailed, "{weak}");
        }
        // Свой список: маршрут BotHub с Opus — сильный; пустой список — сильных нет.
        let own = parse_strong(&json!(["bothub/claude-opus", " Claude-Opus "]));
        assert_eq!(classify(Profile::Auto, Some("bothub/claude-opus-5-5"), "opus", &own), Tier::Short);
        assert_eq!(classify(Profile::Auto, Some("claude-opus-5-5"), "opus", &parse_strong(&json!([]))), Tier::Detailed);
        assert_eq!(classify(Profile::Auto, Some("claude-sonnet-5-5"), "sonnet", &strong), Tier::Detailed);
        // Профиль проекта главнее списка.
        assert_eq!(classify(Profile::parse(&json!("short")), Some("gpt-5"), "opus", &strong), Tier::Short);
        assert_eq!(classify(Profile::parse(&json!("full")), Some("claude-opus-5-5"), "opus", &strong), Tier::Detailed);
        assert_eq!(Profile::parse(&json!("что-то")), Profile::Auto);
    }

    /// Сборка: Opus (модель доски по умолчанию) — короткий системный промпт, фаза и блок плана;
    /// Sonnet — прежние подробные. Правило git проекта (push и слияние сами) агенту не попадает никому.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn task_prompt_and_phase_follow_model_tier() {
        use super::super::{engine, memory, tests};
        let e = tests::env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
        let d = &e.desk;
        let strong = engine::create_task(d, "mega", tests::new_task("сильная")).await.unwrap();
        let weak = engine::create_task(d, "mega", engine::NewTask { model: Some("claude-sonnet-5-5".into()), ..tests::new_task("слабая") }).await.unwrap();
        for id in [&strong.id, &weak.id] {
            engine::move_task(d, "mega", id, "move_to_planning", true).await.unwrap();
        }
        let created = e.fake.created.lock().unwrap().clone();
        assert_eq!(created.len(), 2);
        let git = crate::projects::git_rule(crate::config::GitPolicy::Merge);
        let (short_sys, full_sys) = (&created[0].setup.append, &created[1].setup.append);
        assert!(short_sys.contains("\nEnvironment: git worktree") && !short_sys.contains("Call economy") && !short_sys.contains("YOUR PLAN"), "{short_sys}");
        assert_eq!(short_sys.matches("\nGit: ").count(), 1, "{short_sys}");
        assert!(full_sys.contains("Call economy") && full_sys.contains("YOUR PLAN") && full_sys.contains("Phases arrive as messages"), "{full_sys}");
        assert!(!short_sys.contains(git) && !full_sys.contains(git));
        let short_msg = e.fake.sent_to(&created_sid(d, &strong.id))[0].clone();
        let full_msg = e.fake.sent_to(&created_sid(d, &weak.id))[0].clone();
        assert!(short_msg.contains(&d.config().board.short_prompts.planning) && !short_msg.contains(memory::CLASSIFY_RULE), "{short_msg}");
        assert!(full_msg.contains(&d.config().board.prompts.planning) && full_msg.contains(memory::CLASSIFY_RULE), "{full_msg}");
    }

    fn created_sid(d: &Desk, id: &str) -> String {
        d.board.task("mega", id).unwrap().session_id.unwrap()
    }
}
