use serde_json::Value;

use super::RawModel;

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Разбор списка моделей в любой из форм, которые отдаёт CLIProxy:
/// OpenAI (`{object: "list", data: [{id, owned_by}]}`), Anthropic (`{data: [{id, display_name}],
/// has_more}`), управляющий API (`{models: [...]}`) и просто массив.
pub fn parse_models(v: &Value) -> Vec<RawModel> {
    let items = match v {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => v
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| v.get("models").and_then(Value::as_array))
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        _ => &[],
    };
    let mut out: Vec<RawModel> = Vec::new();
    for item in items {
        let model = match item {
            Value::String(s) => RawModel { id: s.trim().to_string(), display_name: None, owned_by: None },
            Value::Object(_) => RawModel {
                // Gemini отдаёт `name: "models/gemini-…"`.
                id: str_field(item, "id")
                    .or_else(|| str_field(item, "name").map(|n| n.trim_start_matches("models/").to_string()))
                    .unwrap_or_default(),
                display_name: str_field(item, "display_name").or_else(|| str_field(item, "displayName")),
                owned_by: str_field(item, "owned_by").or_else(|| str_field(item, "ownedBy")),
            },
            _ => continue,
        };
        if !model.id.is_empty() && !out.iter().any(|m| m.id == model.id) {
            out.push(model);
        }
    }
    out
}
