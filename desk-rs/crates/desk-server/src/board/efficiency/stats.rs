//! Сводка по ответам модели: счётчики, стоимость, разбор одной или нескольких сессий.

use std::collections::BTreeMap;

use serde::Serialize;

use super::parse::short;
use super::waste::{can_batch, learn_parallel, mark};
use super::{Response, Waste};

/// Результат больше стольких символов — «большой вывод».
pub const BIG_OUTPUT_CHARS: usize = 16_000;
/// Read без offset/limit с результатом больше стольких символов — «файл целиком».
pub const WHOLE_READ_CHARS: usize = 20_000;

/// Сводка по ответам модели.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// Ответов модели (ходов API).
    pub responses: u64,
    /// Из них с вызовами инструментов.
    pub tool_responses: u64,
    /// Ровно с одним вызовом.
    pub single: u64,
    pub calls: u64,
    /// Сообщений модели (владельца, панели): ходов сессии.
    pub turns: u64,
    pub repeats: u64,
    pub bash_chain: u64,
    pub serial: u64,
    /// Лишних вызовов всего (повторы + цепочки + по одному).
    pub wasted: u64,
    pub whole_reads: u64,
    pub big_outputs: u64,
    /// ≈ токенов больших результатов в контексте (символы / 4).
    pub big_output_tokens: u64,
    /// Токены всех ответов (вход + кэш + выход).
    pub tokens: u64,
    /// ≈ токенов на лишние вызовы (доля хода на каждый лишний вызов).
    pub wasted_tokens: u64,
    /// Ответов с несколькими вызовами.
    pub multi: u64,
    /// Стоимость ответов и лишних вызовов, $: по «Ценам моделей» (вход, выход, кэш — по цене
    /// провайдера), у моделей с настоящей стоимостью (BotHub) — с поправкой на неё.
    pub cost: f64,
    pub wasted_cost: f64,
    /// Ответов без цены (модель не в таблице).
    pub unpriced: u64,
    /// Модель не отправила ни одного ответа с несколькими вызовами (из [`NO_PARALLEL_MIN`] и
    /// больше): «по одному» ей не засчитывается.
    pub no_parallel: bool,
    /// Вызовов на ответ с вызовами.
    pub calls_per_response: f64,
    /// Доля ответов ровно с одним вызовом.
    pub single_share: f64,
    /// Доля лишних вызовов.
    pub wasted_share: f64,
}

impl Stats {
    pub(super) fn add(&mut self, o: &Stats) {
        self.responses += o.responses;
        self.tool_responses += o.tool_responses;
        self.single += o.single;
        self.calls += o.calls;
        self.turns += o.turns;
        self.repeats += o.repeats;
        self.bash_chain += o.bash_chain;
        self.serial += o.serial;
        self.whole_reads += o.whole_reads;
        self.big_outputs += o.big_outputs;
        self.big_output_tokens += o.big_output_tokens;
        self.tokens += o.tokens;
        self.wasted_tokens += o.wasted_tokens;
        self.multi += o.multi;
        self.cost += o.cost;
        self.wasted_cost += o.wasted_cost;
        self.unpriced += o.unpriced;
        self.finish();
    }
    fn finish(&mut self) {
        let ratio = |a: u64, b: u64| if b == 0 { 0.0 } else { ((a as f64 / b as f64) * 1000.0).round() / 1000.0 };
        self.wasted = self.repeats + self.bash_chain + self.serial;
        self.calls_per_response = ratio(self.calls, self.tool_responses);
        self.single_share = ratio(self.single, self.tool_responses);
        self.wasted_share = ratio(self.wasted, self.calls);
        self.cost = (self.cost * 1e4).round() / 1e4;
        self.wasted_cost = (self.wasted_cost * 1e4).round() / 1e4;
    }

    /// Умножить стоимость на поправку (настоящая / по таблице).
    pub fn scale_cost(&mut self, k: f64) {
        self.cost *= k;
        self.wasted_cost *= k;
        self.finish();
    }
}

/// Пример лишнего вызова.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Example {
    pub kind: Waste,
    pub what: String,
}

/// Разбор одной или нескольких сессий.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub total: Stats,
    pub models: BTreeMap<String, Stats>,
    pub examples: Vec<Example>,
}

/// С стольких ответов с вызовами видно, что модель не отправляет их вместе.
pub const NO_PARALLEL_MIN: u64 = 10;

impl Analysis {
    fn finish_models(&mut self) {
        for (m, s) in self.models.iter_mut() {
            s.no_parallel = s.multi == 0 && s.tool_responses >= NO_PARALLEL_MIN && !can_batch(m);
        }
    }

    /// Сводка по провайдерам (маршрут CLIProxy или семейство модели).
    pub fn providers(&self) -> BTreeMap<String, Stats> {
        let mut out: BTreeMap<String, Stats> = BTreeMap::new();
        for (m, s) in &self.models {
            out.entry(crate::models::provider_of(m, None, None).to_string()).or_default().add(s);
        }
        out
    }

    pub fn merge(&mut self, o: &Analysis) {
        self.total.add(&o.total);
        for (m, s) in &o.models {
            self.models.entry(m.clone()).or_default().add(s);
        }
        for e in &o.examples {
            if self.examples.len() < 8 && !self.examples.contains(e) {
                self.examples.push(e.clone());
            }
        }
        self.finish_models();
    }
}

/// Сводка по ответам (уже отфильтрованным по сроку); `prices` — «Цены моделей» для стоимости.
pub fn analyze(rs: &[Response], prices: Option<&super::super::prices::CostSettings>) -> Analysis {
    learn_parallel(rs);
    let marks = mark(rs, &can_batch);
    let mut a = Analysis::default();
    for (r, m) in rs.iter().zip(&marks) {
        let s = a.models.entry(if r.model.is_empty() { "?".into() } else { r.model.clone() }).or_default();
        s.responses += 1;
        s.tokens += r.tokens;
        s.turns += u64::from(r.turn_start);
        if !r.calls.is_empty() {
            s.tool_responses += 1;
            s.calls += r.calls.len() as u64;
            s.single += u64::from(r.calls.len() == 1);
        }
        let share = if r.calls.is_empty() { 0 } else { r.tokens / r.calls.len() as u64 };
        s.multi += u64::from(r.calls.len() > 1);
        let turn = super::super::metrics::Turn { model: r.model.clone(), input: r.input, output: r.output, cache_read: r.cache_read, cache_write: r.cache_write, ..Default::default() };
        let cost = prices.and_then(|p| p.resolve(&r.model)).map(|(p, _)| p.cost(&turn));
        match cost {
            Some(c) => s.cost += c,
            None => s.unpriced += 1,
        }
        let cost_share = if r.calls.is_empty() { 0.0 } else { cost.unwrap_or(0.0) / r.calls.len() as f64 };
        for (c, w) in r.calls.iter().zip(m) {
            if c.whole_file && c.result_chars > WHOLE_READ_CHARS {
                s.whole_reads += 1;
            }
            if c.result_chars > BIG_OUTPUT_CHARS {
                s.big_outputs += 1;
                s.big_output_tokens += (c.result_chars / 4) as u64;
            }
            let Some(w) = w else { continue };
            match w {
                Waste::Repeat => s.repeats += 1,
                Waste::BashChain => s.bash_chain += 1,
                Waste::Serial => s.serial += 1,
            }
            s.wasted_tokens += share;
            s.wasted_cost += cost_share;
            let e = Example { kind: *w, what: short(&c.label, 100) };
            if a.examples.len() < 8 && !a.examples.contains(&e) {
                a.examples.push(e);
            }
        }
    }
    for s in a.models.values_mut() {
        s.finish();
        a.total.add(s);
    }
    a.finish_models();
    a
}

/// Подписать ответы маршрутом сессии (`bothub/…`, `cursor/…`): в транскрипте модель без него.
pub fn with_route(rs: &[Response], route: Option<&str>) -> Vec<Response> {
    let mut out = rs.to_vec();
    if let Some(route) = route {
        for r in out.iter_mut().filter(|r| !r.model.is_empty() && !r.model.contains('/')) {
            r.model = format!("{route}/{}", r.model);
        }
    }
    out
}
