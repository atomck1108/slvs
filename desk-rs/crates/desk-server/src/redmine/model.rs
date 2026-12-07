use std::collections::HashMap;

use serde::Deserialize;

use crate::types::Stage;

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Named {
    pub(super) id: i64,
    pub(super) name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawStatus {
    pub(super) id: i64,
    pub(super) name: String,
    #[serde(default)]
    pub(super) is_closed: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawCustomField {
    pub(super) id: i64,
    pub(super) name: String,
    #[serde(default)]
    pub(super) value: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawDetail {
    pub(super) property: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) old_value: Option<String>,
    #[serde(default)]
    pub(super) new_value: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawJournal {
    pub(super) id: i64,
    pub(super) user: Named,
    #[serde(default)]
    pub(super) notes: Option<String>,
    pub(super) created_on: String,
    #[serde(default)]
    pub(super) details: Vec<RawDetail>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawAttachment {
    pub(super) id: i64,
    pub(super) filename: String,
    pub(super) filesize: i64,
    #[serde(default)]
    pub(super) content_type: Option<String>,
    pub(super) content_url: String,
    pub(super) author: Named,
    pub(super) created_on: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RawIssue {
    pub(super) id: i64,
    pub(super) project: Named,
    pub(super) tracker: Named,
    pub(super) status: RawStatus,
    pub(super) priority: Named,
    pub(super) author: Named,
    #[serde(default)]
    pub(super) assigned_to: Option<Named>,
    pub(super) subject: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) custom_fields: Vec<RawCustomField>,
    pub(super) created_on: String,
    pub(super) updated_on: String,
    /// Поля задачи сборки владельца ([`crate::ext::RawIssueExt`]).
    #[serde(flatten)]
    pub(super) ext: crate::ext::RawIssueExt,
    #[serde(default)]
    pub(super) journals: Vec<RawJournal>,
    #[serde(default)]
    pub(super) attachments: Vec<RawAttachment>,
}

pub fn stage_of_status(name: &str, is_closed: bool) -> Stage {
    if is_closed {
        return Stage::Done;
    }
    match name {
        "Новая" | "На паузе" => Stage::New,
        "В работе" | "Разработка" | "Ожидает доработку" => Stage::Dev,
        "Ожидает код-ревью" | "Код-ревью" => Stage::Review,
        "Тестирование" => Stage::Test,
        "Ожидает деплоя" => Stage::Deploy,
        _ => Stage::Dev,
    }
}

pub(super) fn describe_change(d: &RawDetail, statuses: &HashMap<String, String>, fields: &HashMap<String, String>) -> String {
    let from = d.old_value.as_deref().unwrap_or("—");
    let to = d.new_value.as_deref().unwrap_or("—");
    let either = d.new_value.as_deref().or(d.old_value.as_deref()).unwrap_or_default();
    match d.property.as_str() {
        "attachment" => return format!("Файл: {either}"),
        "relation" => return format!("Связь: {} #{either}", d.name),
        "cf" => {
            let field = fields.get(&d.name).cloned().unwrap_or_else(|| format!("#{}", d.name));
            let has = |v: &Option<String>| v.as_deref().is_some_and(|s| !s.is_empty());
            if has(&d.old_value) && has(&d.new_value) {
                return format!("{field}: {from} → {to}");
            }
            return if has(&d.new_value) { format!("{field}: + {to}") } else { format!("{field}: − {from}") };
        }
        _ => {}
    }
    match d.name.as_str() {
        "status_id" => format!(
            "Статус: {} → {}",
            statuses.get(from).map_or(from, String::as_str),
            statuses.get(to).map_or(to, String::as_str)
        ),
        "assigned_to_id" => "Сменился исполнитель".into(),
        "done_ratio" => format!("Готовность: {from}% → {to}%"),
        "subject" => "Изменена тема".into(),
        "description" => "Изменено описание".into(),
        "priority_id" => "Изменён приоритет".into(),
        _ => format!("{}: {from} → {to}", d.name),
    }
}
