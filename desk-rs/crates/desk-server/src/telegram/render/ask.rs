use super::*;

/// Вопрос агента из входа `AskUserQuestion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskQ {
    pub header: String,
    pub question: String,
    pub multi: bool,
    /// (метка, описание).
    pub options: Vec<(String, String)>,
}

/// Вопросы из входа `AskUserQuestion` (`{ questions: [{ question, header, multiSelect, options }] }`).
pub fn questions(input: &Value) -> Vec<AskQ> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    input
        .get("questions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|q| AskQ {
            header: s(q, "header"),
            question: s(q, "question"),
            multi: q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false),
            options: q.get("options").and_then(Value::as_array).into_iter().flatten().map(|o| (s(o, "label"), s(o, "description"))).filter(|(l, _)| !l.is_empty()).collect(),
        })
        .filter(|q| !q.question.is_empty())
        .collect()
}

/// Ответы для CLI, когда ответили на все вопросы: текст вопроса → метки через «, » (как панель).
pub fn answers_of(qs: &[AskQ], picks: &Picks) -> Option<BTreeMap<String, String>> {
    if qs.is_empty() {
        return None;
    }
    qs.iter()
        .enumerate()
        .map(|(i, q)| {
            let a = picks.get(&i).map(|v| v.join(", ")).unwrap_or_default();
            (!a.trim().is_empty()).then(|| (q.question.clone(), a))
        })
        .collect()
}

/// Вопросы агента: текст целиком и кнопки вариантов.
pub(super) fn question_parts(a: &Approval, qs: &[AskQ], picks: &Picks, lines: &mut Vec<Part>, rows: &mut Vec<Vec<(String, Act)>>) {
    let many = qs.len() > 1;
    if many {
        lines.push(Line(format!("Вопросов: {} — ответьте на каждый.", qs.len())));
    }
    for (i, q) in qs.iter().enumerate() {
        let prefix = if many { format!("{}: ", i + 1) } else { String::new() };
        let picked: &[String] = picks.get(&i).map_or(&[], Vec::as_slice);
        lines.push(blank());
        let header = if q.header.is_empty() { String::new() } else { format!("[{}] ", q.header) };
        let ord = if many { format!("{}. ", i + 1) } else { String::new() };
        lines.push(Long(format!("{ord}{header}{}", q.question)));
        if q.multi {
            lines.push(Line("(можно выбрать несколько)".into()));
        }
        for (label, desc) in &q.options {
            let mark = if picked.contains(label) { "✓" } else { "•" };
            let desc = if desc.is_empty() { String::new() } else { format!(" — {}", clip(desc, 300)) };
            lines.push(Line(format!("{mark} {label}{desc}")));
        }
        if let Some(own) = picked.iter().find(|p| !q.options.iter().any(|(l, _)| l == *p)) {
            lines.push(Line(format!("✍ Ваш ответ: {}", clip(own, 300))));
        }
        let buttons: Vec<(String, Act)> = q
            .options
            .iter()
            .enumerate()
            .map(|(j, (label, _))| (format!("{prefix}{}{}", if picked.contains(label) { "✓ " } else { "" }, clip(label, 36)), Act::Pick(a.id.clone(), i, j)))
            .collect();
        for chunk in buttons.chunks(2) {
            rows.push(chunk.to_vec());
        }
        rows.push(vec![(format!("{prefix}✍ Свой ответ"), Act::Custom(a.id.clone(), i))]);
    }
    let multi = qs.iter().any(|q| q.multi);
    lines.push(blank());
    lines.push(Line(if multi {
        "Выберите варианты и нажмите «Отправить ответы»; свой ответ — кнопкой «Свой ответ».".into()
    } else if many {
        "Ответ уйдёт агенту, когда выбраны ответы на все вопросы; свой — кнопкой «Свой ответ».".into()
    } else {
        "Ответ — кнопкой; свой — кнопкой «Свой ответ» или ответом (reply) на это сообщение.".into()
    }));
    if multi {
        rows.push(vec![("Отправить ответы".into(), Act::Submit(a.id.clone()))]);
    }
}
