//! Лишние вызовы: повторы, цепочки shell, чтения по одному.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;

use super::Response;

/// Повтор ищется среди стольких последних вызовов.
pub const REPEAT_WINDOW: usize = 30;
/// Одиночных чтений подряд, с которых остальные считаются лишними.
pub const SERIAL_MIN: usize = 3;

/// Модели, которые хоть раз отправили несколько вызовов в одном ответе (за время работы панели).
fn parallel_seen() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Запомнить модели, которые отправляют вызовы вместе.
pub fn learn_parallel(rs: &[Response]) {
    let mut seen = parallel_seen().lock().unwrap();
    for r in rs.iter().filter(|r| r.calls.len() > 1) {
        seen.insert(r.model.clone());
    }
}

/// Модель умеет несколько вызовов в одном ответе: семейство Claude или уже было видно. Модели
/// других провайдеров через прокси могут не уметь — им «по одному» не считается лишним.
pub fn can_batch(model: &str) -> bool {
    model.is_empty() || crate::models::family_of(model) == "claude" || parallel_seen().lock().unwrap().contains(model)
}

/// Почему вызов лишний.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Waste {
    Repeat,
    BashChain,
    Serial,
}

impl Waste {
    pub fn label(self) -> &'static str {
        match self {
            Waste::Repeat => "повтор",
            Waste::BashChain => "цепочка shell",
            Waste::Serial => "по одному",
        }
    }
}

/// Отметки лишних вызовов: `[ответ][вызов]`.
pub fn mark(rs: &[Response], batch: &dyn Fn(&str) -> bool) -> Vec<Vec<Option<Waste>>> {
    let mut marks: Vec<Vec<Option<Waste>>> = rs.iter().map(|r| vec![None; r.calls.len()]).collect();
    // Повторы: окно ключей с последней правки (новый ход и сжатие тоже сбрасывают).
    // Запуск (сборка, тесты) сбрасывает только повторы команд shell: их вывод мог измениться.
    let mut window: VecDeque<(u64, bool)> = VecDeque::new();
    for (i, r) in rs.iter().enumerate() {
        if r.turn_start || r.after_compact {
            window.clear();
        }
        for (j, c) in r.calls.iter().enumerate() {
            let counts = (c.read_only || c.name == "Bash") && !c.poll;
            if counts && window.iter().any(|w| w.0 == c.key) {
                marks[i][j] = Some(Waste::Repeat);
            }
            if c.edit {
                window.clear();
            } else if c.runs {
                window.retain(|w| !w.1);
            }
            if counts {
                window.push_back((c.key, c.name == "Bash"));
                if window.len() > REPEAT_WINDOW {
                    window.pop_front();
                }
            }
        }
    }
    // Одиночные чтения подряд и цепочки простых команд shell.
    for (a, b) in single_read_runs(rs) {
        let mut k = a;
        while k < b {
            let mut e = k;
            while e < b && rs[e].calls[0].trivial_bash {
                e += 1;
            }
            if e - k >= 2 {
                for m in marks.iter_mut().take(e).skip(k + 1) {
                    m[0].get_or_insert(Waste::BashChain);
                }
            }
            k = e.max(k + 1);
        }
        if b - a >= SERIAL_MIN {
            for (i, m) in marks.iter_mut().enumerate().take(b).skip(a + 1) {
                if batch(&rs[i].model) {
                    m[0].get_or_insert(Waste::Serial);
                }
            }
        }
    }
    marks
}

/// Отрезки `[a, b)` ответов ровно с одним вызовом-чтением подряд (новый ход разрывает).
pub(super) fn single_read_runs(rs: &[Response]) -> Vec<(usize, usize)> {
    let single = |r: &Response| r.calls.len() == 1 && r.calls[0].read_only;
    let mut out = Vec::new();
    let mut i = 0;
    while i < rs.len() {
        if !single(&rs[i]) {
            i += 1;
            continue;
        }
        let a = i;
        i += 1;
        while i < rs.len() && single(&rs[i]) && !rs[i].turn_start && !rs[i].after_compact {
            i += 1;
        }
        out.push((a, i));
    }
    out
}
