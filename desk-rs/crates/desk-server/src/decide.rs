//! Выбор вместо генерации: `decide(контекст, задача, варианты) -> (выбор, уверенность)`.
//!
//! На вход — контекст, задача и пронумерованные варианты (выбор, да/нет — [`Question::yes_no`], оценка
//! по шкале — [`Question::scale`]). Решатели ([`Decider`]) спрашиваются по цепочке ([`chain`]): первый,
//! чья уверенность не ниже порога, решает; ниже — вопрос уходит следующему (сильнее и дороже), а если
//! никто не уверен — вызывающий решает сам (генерирует, спрашивает большую модель или человека).
//!
//! Решение 04.12: локальной decision-модели пока нет (кандидаты — в отчёте задачи #2f00b512: FRIDA-
//! Decisions-V2, T-Decision-1…). Встанет реализацией [`Decider`] первой в [`chain`]; до тех пор решает
//! быстрая модель CLIProxy ([`Llm`]): отвечает номером варианта и уверенностью 0–100, а уверенность
//! берётся из `logprobs` первого токена, если модель их отдаёт, иначе из самооценки.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use serde_json::{json, Value};

use crate::Desk;

/// Порог уверенности по умолчанию.
pub const THRESHOLD: f32 = 0.6;
/// Меньше осталось времени — следующего решателя не спрашиваем.
const MIN_TRY: Duration = Duration::from_millis(250);
/// Вариантов в вопросе не больше (лишние отбрасываются с конца).
pub const MAX_OPTIONS: usize = 40;
/// Символов на вариант в промпте.
const OPTION_CHARS: usize = 300;
/// Самооценки нет и `logprobs` нет — такая уверенность (ниже порога: такой ответ сам не решает).
const UNKNOWN: f32 = 0.5;

/// Что значит «верный ответ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Goal {
    /// Один лучший вариант: уверенность — вероятность именно его.
    #[default]
    Best,
    /// Годится любой подходящий (варианты взаимозаменяемы, как фразы из запаса): уверенность —
    /// вероятность, что выбранный подходит, т. е. `1 − P(ни один не подходит)`.
    AnyFits,
}

/// Вопрос решателю.
#[derive(Debug, Clone, Default)]
pub struct Question {
    pub context: String,
    pub task: String,
    pub options: Vec<String>,
    pub goal: Goal,
}

impl Question {
    pub fn new(context: impl Into<String>, task: impl Into<String>, options: Vec<String>) -> Question {
        Question { context: context.into(), task: task.into(), options, goal: Goal::Best }
    }
    /// Да/нет: вариант 1 — «да», 2 — «нет».
    pub fn yes_no(context: impl Into<String>, task: impl Into<String>) -> Question {
        Question::new(context, task, vec!["yes".into(), "no".into()])
    }
    /// Оценка по шкале 1..=n: вариант k — оценка k.
    pub fn scale(context: impl Into<String>, task: impl Into<String>, n: usize) -> Question {
        Question::new(context, task, (1..=n.max(2)).map(|k| k.to_string()).collect())
    }
    pub fn any_fits(mut self) -> Question {
        self.goal = Goal::AnyFits;
        self
    }
}

/// Откуда уверенность.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Вероятности токенов модели (калиброваннее самооценки).
    Logprobs,
    /// Модель сама назвала число 0–100.
    SelfReport,
    /// Ни того, ни другого — [`UNKNOWN`].
    Unknown,
}

/// Ответ решателя.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    /// Индекс варианта (с нуля); `None` — ни один не подходит.
    pub choice: Option<usize>,
    /// Вероятность, что ответ (вариант или «ни один») верен, 0..=1.
    pub confidence: f32,
    pub source: Source,
    /// Кто решил: имя решателя/модели.
    pub by: String,
}

/// Итог [`decide`].
#[derive(Debug, Clone, Default)]
pub struct Verdict {
    /// Самый уверенный ответ (в том числе ниже порога).
    pub pick: Option<Pick>,
    /// Уверенность не ниже порога — ответу можно верить.
    pub sure: bool,
    /// Ошибки решателей по порядку (для журнала).
    pub errors: Vec<String>,
}

impl Verdict {
    /// Уверенно выбран вариант — его индекс.
    pub fn chosen(&self) -> Option<usize> {
        if self.sure {
            self.pick.as_ref().and_then(|p| p.choice)
        } else {
            None
        }
    }
}

/// Решатель: локальная decision-модель (позже) или LLM ([`Llm`]); в тестах — [`fake::Fixed`].
#[async_trait]
pub trait Decider: Send + Sync {
    fn name(&self) -> String;
    /// Ответ не дольше `budget`.
    async fn choose(&self, q: &Question, budget: Duration) -> anyhow::Result<Pick>;
}

/// Спросить решателей по порядку: первый уверенный (не ниже `threshold`) решает; ошибки и неуверенные
/// ответы передают вопрос дальше. Весь вызов — не дольше `budget`.
pub async fn decide(chain: &[Arc<dyn Decider>], q: &Question, threshold: f32, budget: Duration) -> Verdict {
    let start = Instant::now();
    let mut out = Verdict::default();
    if q.options.is_empty() {
        out.errors.push("нет вариантов".into());
        return out;
    }
    for d in chain {
        let left = budget.saturating_sub(start.elapsed());
        if left < MIN_TRY {
            out.errors.push(format!("{}: не успела за {} мс", d.name(), budget.as_millis()));
            break;
        }
        match tokio::time::timeout(left, d.choose(q, left)).await {
            Ok(Ok(p)) => {
                let sure = p.confidence >= threshold;
                if out.pick.as_ref().is_none_or(|b| p.confidence > b.confidence) {
                    out.pick = Some(p);
                }
                if sure {
                    out.sure = true;
                    return out;
                }
            }
            Ok(Err(e)) => out.errors.push(format!("{}: {e:#}", d.name())),
            Err(_) => out.errors.push(format!("{}: таймаут", d.name())),
        }
    }
    out
}

static TEST_OVERRIDE: Lazy<Mutex<HashMap<PathBuf, Arc<dyn Decider>>>> = Lazy::new(Default::default);

/// Подставить решателя для папки данных (тесты): он один составит [`chain`].
pub fn set_for_tests(data_dir: &Path, d: Arc<dyn Decider>) {
    TEST_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).insert(data_dir.to_path_buf(), d);
}

/// Локальная decision-модель. Пока нет (решение 04.12: без локального рантайма) — `None`.
fn local(_desk: &Desk) -> Option<Arc<dyn Decider>> {
    None
}

/// Цепочка решателей: подмена теста; иначе локальная модель (когда появится), затем быстрые модели
/// `models` через CLIProxy. Нет CLIProxy и локальной — пусто (вызывающий ведёт себя как без выбора).
pub fn chain(desk: &Desk, models: &[String]) -> Vec<Arc<dyn Decider>> {
    if let Some(d) = TEST_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).get(&desk.paths.data_dir) {
        return vec![d.clone()];
    }
    let mut out: Vec<Arc<dyn Decider>> = local(desk).into_iter().collect();
    if !models.is_empty() {
        if let Ok(t) = crate::cliproxy::cliproxy_target(&*desk.env) {
            out.push(Arc::new(Llm::new(desk.http.clone(), &t.base_url, &t.token, models.to_vec())));
        }
    }
    out
}

/// Быстрые модели для выбора: две дешёвые открытые из CLIProxy (доступные, маленькие первыми,
/// `models::pick_open`), за ними две дешёвые доски (суммаризатор, роутер или запасные куратора).
pub async fn fast_models(desk: &Arc<Desk>, pid: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(info) = crate::models::model_list(desk, false).await {
        let ids: Vec<String> = info.models.iter().filter(|m| m.available && m.exhausted.is_none()).map(|m| m.id.clone()).collect();
        out.extend(crate::models::pick_open(&ids).into_iter().take(2));
    }
    let mut cheap = desk.config().board.memory.summarizer.clone();
    if cheap.is_empty() {
        cheap = desk.config().router.models.clone();
    }
    if cheap.is_empty() {
        let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
        cheap = desk.failover.usable(&*env, pid, crate::failover::Role::Curator).await;
    }
    for m in cheap.into_iter().filter(|m| !m.trim().is_empty()).take(2) {
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

/// Выбор LLM через CLIProxy (Chat Completions): ответ — номер варианта и уверенность одной строкой.
pub struct Llm {
    http: reqwest::Client,
    base_url: String,
    token: String,
    models: Vec<String>,
}

impl Llm {
    pub fn new(http: reqwest::Client, base_url: &str, token: &str, models: Vec<String>) -> Llm {
        Llm { http, base_url: base_url.trim_end_matches('/').to_string(), token: token.to_string(), models }
    }
}

/// Системный промпт выбора.
pub fn system_prompt(goal: Goal) -> String {
    let what = match goal {
        Goal::Best => "that this option is the right choice",
        Goal::AnyFits => "that the chosen option fits",
    };
    format!(
        "You are a decision model: you do not write text, you choose one of the given options. Read the context and the task, then reply with exactly two numbers separated by a space: the number of the chosen option (0 if no option fits) and your confidence from 0 to 100 {what}. Example: `2 85`. Nothing else."
    )
}

/// Сообщение с контекстом, задачей и вариантами (`0` — ни один не подходит).
pub fn user_prompt(q: &Question) -> String {
    let mut t = String::new();
    if !q.context.trim().is_empty() {
        t.push_str(&format!("Context:\n{}\n\n", q.context.trim()));
    }
    t.push_str(&format!("Task: {}\n\nOptions:\n0. none of the options fits", q.task.trim()));
    for (i, o) in q.options.iter().take(MAX_OPTIONS).enumerate() {
        let o: String = o.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(OPTION_CHARS).collect();
        t.push_str(&format!("\n{}. {o}", i + 1));
    }
    t
}

/// Номер варианта (0..=n) и самооценка (0..=1) из ответа вида `2 85`, `2`, `Option 2, 0.9`.
pub fn parse_answer(text: &str, n: usize) -> Option<(usize, Option<f32>)> {
    let nums: Vec<&str> = text.split(|c: char| !(c.is_ascii_digit() || c == '.')).map(|s| s.trim_matches('.')).filter(|s| !s.is_empty()).collect();
    let choice: usize = nums.first()?.parse().ok()?;
    if choice > n {
        return None;
    }
    let conf = nums.get(1).and_then(|s| s.parse::<f32>().ok()).map(|c| if c > 1.0 { c / 100.0 } else { c }).map(|c| c.clamp(0.0, 1.0));
    Some((choice, conf))
}

/// Уверенность из `logprobs` первого токена-числа: распределение по токенам-числам `0..=n` из
/// `top_logprobs`. `Best` — вероятность выбранного номера (если номер — один токен), `AnyFits` —
/// `1 − P(0)` для выбранного варианта и `P(0)` для «ни один».
pub fn logprob_confidence(v: &Value, choice: usize, n: usize, goal: Goal) -> Option<f32> {
    let content = v.pointer("/choices/0/logprobs/content")?.as_array()?;
    let first = content.iter().find(|t| t.get("token").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty() && !s.trim().starts_with('`')))?;
    let mut probs: HashMap<usize, f32> = HashMap::new();
    let mut add = |tok: &str, lp: f64| {
        if let Ok(k) = tok.trim().parse::<usize>() {
            if k <= n {
                *probs.entry(k).or_default() += lp.exp() as f32;
            }
        }
    };
    match first.get("top_logprobs").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        Some(top) => {
            for t in top {
                if let (Some(tok), Some(lp)) = (t.get("token").and_then(Value::as_str), t.get("logprob").and_then(Value::as_f64)) {
                    add(tok, lp);
                }
            }
        }
        None => add(first.get("token")?.as_str()?, first.get("logprob")?.as_f64()?),
    }
    let total: f32 = probs.values().sum();
    if total <= 0.0 {
        return None;
    }
    let p = |k: usize| probs.get(&k).copied().unwrap_or(0.0) / total;
    let first_tok = first.get("token")?.as_str()?.trim();
    match goal {
        Goal::AnyFits if choice > 0 => Some(1.0 - p(0)),
        _ if first_tok == choice.to_string() => Some(p(choice)),
        _ => None,
    }
}

/// Токенов на ответ: номер и число с запасом на пробелы и обёртки.
const ANSWER_TOKENS: u32 = 16;
/// Рассуждающей модели (сначала думает, потом отвечает) — с запасом на рассуждение.
const THINKER_TOKENS: u32 = 400;

/// Модели, у которых ответ в [`ANSWER_TOKENS`] не уместился (пусто, `finish_reason: length`).
static THINKERS: Lazy<Mutex<std::collections::HashSet<String>>> = Lazy::new(Default::default);

fn cut_by_length(v: &Value) -> bool {
    let empty = v.pointer("/choices/0/message/content").and_then(Value::as_str).is_none_or(|t| t.trim().is_empty());
    empty && matches!(v.pointer("/choices/0/finish_reason").and_then(Value::as_str), Some("length" | "max_tokens"))
}

impl Llm {
    fn body(model: &str, q: &Question, logprobs: bool, room: u32) -> Value {
        let mut b = json!({
            "model": model,
            "max_tokens": room,
            "temperature": 0,
            "messages": [{ "role": "system", "content": system_prompt(q.goal) }, { "role": "user", "content": user_prompt(q) }],
        });
        if logprobs {
            b["logprobs"] = json!(true);
            b["top_logprobs"] = json!(10);
        }
        b
    }

    /// Ответ модели в [`Pick`]; `None` — ответ не разобран.
    pub fn pick_of(model: &str, v: &Value, q: &Question) -> Option<Pick> {
        let n = q.options.len().min(MAX_OPTIONS);
        let text = v.pointer("/choices/0/message/content").and_then(Value::as_str)?;
        let (choice, said) = parse_answer(text, n)?;
        let (confidence, source) = match (logprob_confidence(v, choice, n, q.goal), said) {
            (Some(c), _) => (c, Source::Logprobs),
            (None, Some(c)) => (c, Source::SelfReport),
            (None, None) => (UNKNOWN, Source::Unknown),
        };
        Some(Pick { choice: choice.checked_sub(1), confidence, source, by: model.to_string() })
    }
}

#[async_trait]
impl Decider for Llm {
    fn name(&self) -> String {
        format!("llm:{}", self.models.join(","))
    }

    async fn choose(&self, q: &Question, budget: Duration) -> anyhow::Result<Pick> {
        let start = Instant::now();
        let mut last = anyhow::anyhow!("нет модели");
        for m in &self.models {
            let mut room = if THINKERS.lock().unwrap_or_else(|e| e.into_inner()).contains(m) { THINKER_TOKENS } else { ANSWER_TOKENS };
            let mut tries = vec![true, false];
            while let Some(logprobs) = tries.first().copied() {
                tries.remove(0);
                let left = budget.saturating_sub(start.elapsed());
                if left < MIN_TRY {
                    return Err(last.context("не успела"));
                }
                match crate::model_router::ask_json(&self.http, &self.base_url, &self.token, &Self::body(m, q, logprobs, room), left).await {
                    Ok(v) => match Self::pick_of(m, &v, q) {
                        Some(p) => return Ok(p),
                        // Рассуждающая модель не успела ответить — ещё раз с запасом (и впредь сразу так).
                        None if room == ANSWER_TOKENS && cut_by_length(&v) => {
                            THINKERS.lock().unwrap_or_else(|e| e.into_inner()).insert(m.clone());
                            room = THINKER_TOKENS;
                            tries.insert(0, logprobs);
                        }
                        None => {
                            let text: String = v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").chars().take(80).collect();
                            last = anyhow::anyhow!("{m}: не номер варианта: «{text}»");
                            break;
                        }
                    },
                    // Запрос с `logprobs` отвергнут (не все провайдеры их знают) — тот же без них.
                    Err(e) if logprobs && e.to_string().starts_with("HTTP 4") => last = e,
                    Err(e) => {
                        last = anyhow::anyhow!("{m}: {e:#}");
                        break;
                    }
                }
            }
        }
        Err(last)
    }
}

/// Подделки для тестов.
pub mod fake {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Всегда один ответ: вариант `choice` (с нуля; `None` — ни один) с уверенностью `confidence`.
    pub struct Fixed {
        pub choice: Option<usize>,
        pub confidence: f32,
        pub calls: AtomicUsize,
        pub delay: Duration,
        pub seen: Mutex<Vec<Question>>,
    }

    impl Fixed {
        pub fn new(choice: Option<usize>, confidence: f32) -> Fixed {
            Fixed { choice, confidence, calls: AtomicUsize::new(0), delay: Duration::ZERO, seen: Mutex::new(Vec::new()) }
        }
        pub fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl Decider for Fixed {
        fn name(&self) -> String {
            "fake".into()
        }
        async fn choose(&self, q: &Question, _budget: Duration) -> anyhow::Result<Pick> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push(q.clone());
            tokio::time::sleep(self.delay).await;
            Ok(Pick { choice: self.choice, confidence: self.confidence, source: Source::SelfReport, by: "fake".into() })
        }
    }

    /// Всегда ошибка.
    pub struct Broken;

    #[async_trait]
    impl Decider for Broken {
        fn name(&self) -> String {
            "broken".into()
        }
        async fn choose(&self, _q: &Question, _budget: Duration) -> anyhow::Result<Pick> {
            anyhow::bail!("сломан")
        }
    }
}

#[cfg(test)]
#[path = "decide_tests.rs"]
mod tests;
