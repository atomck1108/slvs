use super::*;

// ---------- размер ----------

pub fn parse_size(s: &str) -> Option<&'static str> {
    match s.trim().to_lowercase().as_str() {
        "s" | "xs" | "small" | "маленькая" | "маленький" | "мелкая" | "мелкий" => Some("S"),
        "m" | "medium" | "средняя" | "средний" => Some("M"),
        "l" | "xl" | "large" | "большая" | "большой" | "крупная" | "крупный" => Some("L"),
        _ => None,
    }
}

const SMALL_WORDS: [&str; 16] =
    ["опечат", "typo", "переименов", "rename", "подпись", "надпис", "текст кнопки", "цвет", "отступ", "версию", "bump", "строку", "комментари", "readme", "лог-сообщ", "tooltip"];
const LARGE_WORDS: [&str; 12] = ["рефактор", "refactor", "архитектур", "миграц", "переписать", "rewrite", "новый модуль", "новую подсистем", "redesign", "переделать всё", "с нуля", "end-to-end"];

/// Дешёвая оценка размера: S — коротко и мелкая правка (слово-признак или один файл), L — длинно,
/// много файлов или крупное слово, иначе M. Осторожно с S: она может идти без Planning.
pub fn estimate_size(title: &str, description: &str) -> &'static str {
    let text = format!("{title}\n{description}");
    let lower = text.to_lowercase();
    let chars = text.chars().count();
    let paths = paths_in_text(&text).len();
    if chars > 1500 || paths >= 6 || LARGE_WORDS.iter().any(|w| lower.contains(w)) {
        return "L";
    }
    if chars <= 240 && paths <= 1 && (SMALL_WORDS.iter().any(|w| lower.contains(w)) || paths == 1) {
        return "S";
    }
    "M"
}

/// Подсказка решателя: S — с такой уверенностью, не меньше (S пропускает Planning).
pub const SIZE_S_CONFIDENCE: f32 = 0.8;
const SIZES: [&str; 3] = ["S", "M", "L"];

/// Вопрос решателю о размере задачи.
pub fn size_question(title: &str, description: &str) -> crate::decide::Question {
    let desc: String = description.chars().take(2500).collect();
    crate::decide::Question::new(
        format!("Task title: {title}\nDescription:\n{}", desc.trim()),
        "Estimate the size of this coding-agent task.",
        vec![
            "S — a small local change, about an hour of agent work (typo, rename, one small fix)".into(),
            "M — several hours: a feature or fix across a few files with tests".into(),
            "L — more: a new subsystem, a large refactor or many files".into(),
        ],
    )
}

/// Размер из ответа решателя; `None` — не уверен (оценка по словам остаётся).
pub fn size_of_verdict(v: &crate::decide::Verdict) -> Option<&'static str> {
    let i = v.chosen()?;
    let size = *SIZES.get(i)?;
    let conf = v.pick.as_ref().map(|p| p.confidence).unwrap_or(0.0);
    (size != "S" || conf >= SIZE_S_CONFIDENCE).then_some(size)
}

/// После заведения без размера: решатель уточняет оценку `size_est` в фоне. Это подсказка: свой
/// размер задачи (`Task::size`) не трогается, неуверенность и ошибка оставляют оценку по словам.
pub fn spawn_size_hint(desk: &Arc<Desk>, pid: &str, t: &Task) {
    if t.size.as_deref().and_then(parse_size).is_some() || t.sched.size_est.is_none() {
        return;
    }
    let (desk, pid, id, title, description) = (desk.clone(), pid.to_string(), t.id.clone(), t.title.clone(), t.description.clone());
    tokio::spawn(async move {
        let chain = crate::decide::chain(&desk, &crate::decide::fast_models(&desk, &pid).await);
        if chain.is_empty() {
            return;
        }
        let v = crate::decide::decide(&chain, &size_question(&title, &description), crate::decide::THRESHOLD, Duration::from_secs(8)).await;
        let Some(size) = size_of_verdict(&v) else { return };
        let conf = v.pick.as_ref().map(|p| (p.by.clone(), p.confidence)).unwrap_or_default();
        let changed = desk.board.update(&pid, |b| {
            let t = b.task_mut(&id)?;
            // Пока решали, размер задали или задача ушла в работу — не трогаем.
            if t.size.is_some() || t.status != "backlog" {
                return None;
            }
            let before = t.sched.size_est.replace(size.to_string());
            (before.as_deref() != Some(size)).then(|| before.unwrap_or_default())
        });
        if let Ok(Some(before)) = changed {
            desk.board.log(&pid, &id, "size", &format!("размер — подсказка {size} ({}, {:.0} %), по словам было {before}", conf.0, conf.1 * 100.0));
            super::session::changed(&desk, &pid);
        }
    });
}
