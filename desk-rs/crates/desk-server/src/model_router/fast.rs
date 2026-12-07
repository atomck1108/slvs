//! Быстрый путь маршрутизатора: модель выбирается решателем (`crate::decide`) из списка допустимых
//! моделей — номер варианта и уверенность вместо JSON от Grok (до 20 с). Что нельзя доверить выбору,
//! отсекается заранее: модели подписки Claude при остановке на 95 % или у порога окон, платные без
//! `router.allowPaid` (как [`super::choosable`]). Не уверен, «ни одна», ошибка, вариантов больше
//! [`crate::decide::MAX_OPTIONS`] — прежний маршрутизатор ([`super::decide`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::claude_stop::is_claude_account;
use crate::decide::{Decider, Question, Verdict};
use crate::models::ModelEntry;

use super::{choosable, model_note, Decision, RouterConfig, RouterContext, RouterTask};

/// Окно подписки Claude заполнено на столько — у порога: модели подписки не предлагаются.
pub const NEAR_LIMIT: f64 = 0.9;
/// Весь быстрый выбор — не дольше.
pub const BUDGET: Duration = Duration::from_secs(6);

pub const TASK: &str = "Pick the model that should run this coding-agent task (the agent is Claude Code CLI with tools; CLIProxy translates requests to any listed model).";

const RULES: &str = "Rules: hard code work (architecture, debugging, many files) — a strong model, Claude by default when it is in the list; \
tasks Claude may refuse under its policies (explicit content, offensive security tooling, grey-zone scraping, image generation) — a strong non-Claude model; \
long mechanical edits — a cheaper model; mind spending (Cursor monthly quota, BotHub pay-as-you-go); \
model results in this project: prefer models with better results, avoid ones with many returns.";

/// Подписка Claude недоступна для работы: остановлена на 95 % или каждое включённое окно у порога.
pub fn claude_unavailable(ctx: &RouterContext) -> bool {
    if ctx.claude_stopped {
        return true;
    }
    let Some(l) = &ctx.limits else { return false };
    let accounts: Vec<_> = l.accounts.iter().filter(|a| is_claude_account(a) && !a.disabled).collect();
    if accounts.is_empty() {
        return l.accounts.iter().any(is_claude_account);
    }
    accounts.iter().all(|a| {
        [a.five_hour.utilization, a.seven_day.utilization].into_iter().chain(a.other_windows.iter().map(|o| o.utilization)).any(|u| u.is_some_and(|u| u >= NEAR_LIMIT))
    })
}

/// Модели-варианты быстрого выбора: допустимые ([`choosable`]) из моделей доски (`ctx.preferred`,
/// если заданы), без подписки Claude, когда она недоступна.
pub fn candidates(ctx: &RouterContext) -> Vec<&ModelEntry> {
    let no_claude = claude_unavailable(ctx);
    let wanted = |m: &ModelEntry| ctx.preferred.is_empty() || ctx.preferred.iter().any(|p| p.eq_ignore_ascii_case(&m.id));
    choosable(ctx).filter(|m| wanted(m) && !(no_claude && (m.provider == "claude" || crate::models::is_claude_subscription(Some(&m.id))))).collect()
}

fn pct(u: Option<f64>) -> String {
    u.map(|u| format!("{:.0} %", u * 100.0)).unwrap_or_else(|| "?".into())
}

/// Вопрос решателю и id моделей по номерам вариантов; `None` — выбирать не из чего или слишком много.
pub fn question(task: &RouterTask, ctx: &RouterContext) -> Option<(Question, Vec<String>)> {
    let list = candidates(ctx);
    // Одна модель — не выбор: пусть решает маршрутизатор из всего списка.
    if list.len() < 2 || list.len() > crate::decide::MAX_OPTIONS {
        return None;
    }
    let stats = |id: &str| {
        task.model_stats.iter().find(|s| s.get("m").and_then(|m| m.as_str()) == Some(id)).map(|s| format!("; results here: {s}")).unwrap_or_default()
    };
    let options: Vec<String> = list
        .iter()
        .map(|m| {
            let (cost, tools) = model_note(m);
            format!("{} — provider {}; {cost}; {tools}{}", m.id, m.provider, stats(&m.id))
        })
        .collect();
    let ids: Vec<String> = list.iter().map(|m| m.id.clone()).collect();
    let mut c = format!("Task title: {}\nPhase: {}\nProject: {}", task.title, task.phase, task.project);
    if !task.stack.is_empty() {
        c.push_str(&format!(" (repos: {})", task.stack.join(", ")));
    }
    let desc: String = task.description.chars().take(2500).collect();
    if !desc.trim().is_empty() {
        c.push_str(&format!("\nDescription:\n{}", desc.trim()));
    }
    if !task.attachments.is_empty() {
        c.push_str(&format!("\nAttachments: {}", task.attachments.join(", ")));
    }
    let mut limits = Vec::new();
    if ctx.claude_stopped {
        limits.push("Claude subscription stopped at 95 % (its models are not offered)".to_string());
    } else if let Some(l) = &ctx.limits {
        for a in l.accounts.iter().filter(|a| is_claude_account(a)) {
            limits.push(format!("Claude {}: 5h {}, week {}{}", a.label, pct(a.five_hour.utilization), pct(a.seven_day.utilization), if a.disabled { " (disabled)" } else { "" }));
        }
    }
    if let Some((used, quota)) = ctx.cursor {
        limits.push(format!("Cursor month tokens {used}{}", quota.map(|q| format!(" of {q}")).unwrap_or_default()));
    }
    if let Some((n, cost, _)) = ctx.bothub {
        limits.push(format!("BotHub 30 days: {n} requests, {cost:.2} $"));
    }
    if !limits.is_empty() {
        c.push_str(&format!("\nLimits: {}", limits.join("; ")));
    }
    c.push_str(&format!("\n{RULES}"));
    Some((Question::new(c, TASK, options), ids))
}

/// Решение из уверенного ответа; иначе — почему решает прежний маршрутизатор.
pub fn decision_of(v: &Verdict, ids: &[String]) -> Result<Decision, String> {
    let conf = v.pick.as_ref().map(|p| p.confidence).unwrap_or(0.0);
    match (v.chosen(), &v.pick) {
        (Some(i), Some(p)) if i < ids.len() => Ok(Decision {
            model: Some(ids[i].clone()),
            reason: format!("Быстрый выбор: {} (уверенность {:.0} %).", p.by, conf * 100.0),
            router: Some(format!("decide:{}", p.by)),
            ..Decision::default()
        }),
        (Some(i), _) => Err(format!("быстрый выбор: вариант {} вне списка", i + 1)),
        _ if v.sure => Err("быстрый выбор: ни одна модель не подходит".into()),
        _ if v.pick.is_some() => Err(format!("быстрый выбор не уверен ({:.0} %)", conf * 100.0)),
        _ if !v.errors.is_empty() => Err(format!("быстрый выбор: {}", v.errors.join("; "))),
        _ => Err("быстрый выбор: нет решателя".into()),
    }
}

/// Сначала решатели `chain`, затем (не уверены, ошиблись, нечего выбирать) — прежний маршрутизатор.
/// Время решения — в `Decision::ms`, судьба быстрого выбора — в `Decision::quick`.
pub async fn decide_fast_first(chain: &[Arc<dyn Decider>], cfg: &RouterConfig, http: &reqwest::Client, base_url: &str, token: &str, task: &RouterTask, ctx: &RouterContext) -> Decision {
    let start = Instant::now();
    let quick = if !cfg.decide || chain.is_empty() {
        None
    } else {
        match question(task, ctx) {
            None => Some("быстрый выбор: из моделей доски выбирать не из чего (меньше 2) или их больше 40".to_string()),
            Some((q, ids)) => {
                let v = crate::decide::decide(chain, &q, crate::decide::THRESHOLD, BUDGET).await;
                match decision_of(&v, &ids) {
                    Ok(d) => {
                        let ms = start.elapsed().as_millis() as u64;
                        return Decision { claude_stopped: ctx.claude_stopped, at: chrono::Utc::now().to_rfc3339(), ms, ..d };
                    }
                    Err(why) => Some(why),
                }
            }
        }
    };
    let mut d = super::decide(cfg, http, base_url, token, task, ctx).await;
    d.quick = quick;
    d.ms = start.elapsed().as_millis() as u64;
    d
}
