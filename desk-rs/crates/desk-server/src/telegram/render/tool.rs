use super::*;

fn bool_in(input: &Value, key: &str) -> bool {
    input.get(key).and_then(Value::as_bool) == Some(true)
}

pub(super) fn str_in<'a>(input: &'a Value, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or("")
}

/// «- было / + стало» для блока кода правки.
fn diff(old: &str, new: &str) -> String {
    let side = |s: &str, sign: char| s.lines().map(|l| format!("{sign} {l}")).collect::<Vec<_>>().join("\n");
    match (old.is_empty(), new.is_empty()) {
        (true, _) => side(new, '+'),
        (_, true) => side(old, '-'),
        _ => format!("{}\n{}", side(old, '-'), side(new, '+')),
    }
}

/// Что именно просит инструмент: строка «Просит: …», куски с сутью вызова и «Если разрешить: …».
pub(super) fn tool_body(a: &Approval) -> (String, Vec<Part>, String) {
    let input = &a.input;
    let path = ["file_path", "notebook_path", "path"].iter().map(|k| str_in(input, k)).find(|p| !p.is_empty()).unwrap_or("");
    let file = std::path::Path::new(path).file_name().and_then(|f| f.to_str()).unwrap_or(path).to_string();
    match a.tool_name.as_str() {
        "Bash" => {
            let cmd = [str_in(input, "command"), &a.command, &a.summary].into_iter().find(|c| !c.trim().is_empty()).unwrap_or("").to_string();
            let bg = bool_in(input, "run_in_background");
            ("выполнить команду".into(), vec![Code("bash", cmd)], format!("команда выполнится{}", if bg { " в фоне" } else { "" }))
        }
        "Edit" if !path.is_empty() => {
            let all = bool_in(input, "replace_all");
            let parts = vec![Line(format!("Файл: {path}")), Code("diff", diff(str_in(input, "old_string"), str_in(input, "new_string")))];
            (format!("изменить файл {file}"), parts, format!("в файле строки «-» заменятся на «+»{}", if all { " везде, где встречаются" } else { "" }))
        }
        "MultiEdit" if !path.is_empty() => {
            let edits: Vec<&Value> = input.get("edits").and_then(Value::as_array).into_iter().flatten().collect();
            let text = edits.iter().map(|e| diff(str_in(e, "old_string"), str_in(e, "new_string"))).collect::<Vec<_>>().join("\n…\n");
            (format!("изменить файл {file} ({} правок)", edits.len()), vec![Line(format!("Файл: {path}")), Code("diff", text)], "в файле строки «-» заменятся на «+»".into())
        }
        "Write" if !path.is_empty() => {
            let content = str_in(input, "content");
            let lines = content.lines().count();
            (format!("записать файл {file}"), vec![Line(format!("Файл: {path} · {lines} строк")), Code("", content.to_string())], "файл будет создан или перезаписан этим текстом".into())
        }
        "NotebookEdit" if !path.is_empty() => {
            (format!("изменить блокнот {file}"), vec![Line(format!("Файл: {path}")), Code("", str_in(input, "new_source").to_string())], "ячейка блокнота изменится".into())
        }
        "Read" if !path.is_empty() => (format!("прочитать файл {file}"), vec![Line(format!("Файл: {path}"))], "агент увидит содержимое файла".into()),
        "Grep" | "Glob" => {
            let mut parts = vec![Line(format!("Шаблон: {}", str_in(input, "pattern")))];
            if !path.is_empty() {
                parts.push(Line(format!("Где: {path}")));
            }
            ("искать по файлам".into(), parts, "агент увидит найденное".into())
        }
        "WebFetch" => {
            let mut parts = vec![Line(format!("Адрес: {}", str_in(input, "url")))];
            if !str_in(input, "prompt").is_empty() {
                parts.push(Long(format!("Что ищет: {}", str_in(input, "prompt"))));
            }
            ("открыть страницу".into(), parts, "агент скачает страницу и прочитает её".into())
        }
        "WebSearch" => ("искать в интернете".into(), vec![Line(format!("Запрос: {}", str_in(input, "query")))], "агент получит результаты поиска".into()),
        tool => {
            let body = match input.as_object().filter(|o| !o.is_empty()) {
                Some(_) => Code("json", serde_json::to_string_pretty(input).unwrap_or_default()),
                None => Long(if a.command.trim().is_empty() { a.summary.clone() } else { a.command.clone() }),
            };
            (format!("вызвать {tool}"), vec![body], "инструмент выполнится с этими параметрами".into())
        }
    }
}
