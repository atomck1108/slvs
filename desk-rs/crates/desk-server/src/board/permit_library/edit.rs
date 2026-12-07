//! Изменения: разрешения проекта, массовое включение, свои записи библиотеки.

use std::path::Path;

use serde_json::{json, Value};

use super::apply::{cwd_settings_files, is_danger};
use super::library::{guess_category, library};
use super::store::{store_of, update_project};
use super::view::{err, view};
use super::{canonical, parse, project_perms, seeded, update_store, Entry, Risk, LIVE_PROJECT, LIVE_TOP};
use crate::app::ApiError;
use crate::Desk;

/// Проверить включаемые id: есть в библиотеке и не опасные.
fn check_ids(desk: &Desk, ids: &[String]) -> Result<(), ApiError> {
    let store = store_of(&desk.paths.data_dir);
    let (all, _) = library(&store, &desk.env.home(), &cwd_settings_files(desk));
    for id in ids {
        let en = all.iter().find(|x| &x.id == id).ok_or_else(|| err(400, format!("Нет записи «{id}» в библиотеке")))?;
        if let Some(why) = is_danger(en, &desk.env.home()) {
            return Err(err(400, format!("{}: {why}", en.pattern)));
        }
    }
    Ok(())
}

/// Сохранить разрешения проекта: `{ allow?, learned?, suggestAfter? }`.
pub fn save_project(desk: &Desk, pid: &str, b: &Value) -> Result<Value, ApiError> {
    let strings = |k: &str| b.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>());
    let allow = strings("allow");
    if let Some(ids) = &allow {
        check_ids(desk, ids)?;
    }
    let learned = strings("learned");
    if let Some(l) = &learned {
        for p in l {
            parse(p).map_err(|e| err(400, format!("{p}: {e}")))?;
        }
    }
    let after = b.get("suggestAfter").and_then(Value::as_u64);
    update_project(&desk.paths.data_dir, pid, |o| {
        if let Some(a) = allow {
            let mut a = a;
            a.dedup();
            o.insert("allow".into(), json!(a));
        }
        if let Some(l) = learned {
            o.insert("learned".into(), json!(l.iter().map(|p| canonical(p)).collect::<Vec<_>>()));
        }
        if let Some(n) = after {
            o.insert("suggestAfter".into(), json!(n.min(100)));
        }
    })
    .map_err(|e| err(400, e))?;
    view(desk, pid)
}

/// Массово: `{ on: bool, category?: "…", safe?: true }`. Публикацию и опасное массово не включить никогда;
/// `safe` — только чтение и правки (`read`, `write`) всех категорий.
pub fn bulk(desk: &Desk, pid: &str, b: &Value) -> Result<Value, ApiError> {
    let on = b["on"].as_bool().ok_or_else(|| err(400, "Нужно on: true|false"))?;
    let category = b["category"].as_str();
    let safe = b["safe"].as_bool().unwrap_or(false);
    let v = view(desk, pid)?;
    let mut allow: Vec<String> = project_perms(&desk.paths.data_dir, pid).allow;
    for en in v["entries"].as_array().into_iter().flatten() {
        let id = en["id"].as_str().unwrap_or_default().to_string();
        let in_scope = category.is_none_or(|c| en["category"].as_str() == Some(c)) && !(en["hidden"].as_bool().unwrap_or(false) && on);
        if !in_scope {
            continue;
        }
        let risk = en["risk"].as_str().unwrap_or("");
        if on {
            let ok = en["state"] == "off" && risk != "publish" && risk != "danger" && (!safe || matches!(risk, "read" | "write"));
            if ok && !allow.contains(&id) {
                allow.push(id);
            }
        } else {
            allow.retain(|x| *x != id);
        }
    }
    save_project(desk, pid, &json!({ "allow": allow }))
}

/// Своя запись библиотеки: `{ id?, pattern, category, sub?, description, risk }`; без id — новая.
pub fn save_custom(data_dir: &Path, b: &Value, source: &str) -> Result<Entry, String> {
    let pattern = canonical(b["pattern"].as_str().unwrap_or(""));
    parse(&pattern)?;
    let risk: Risk = serde_json::from_value(b["risk"].clone()).map_err(|_| "Риск: read, write, delete, publish, network или danger".to_string())?;
    let category = b["category"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(guess_category(&pattern)).to_string();
    let description = b["description"].as_str().unwrap_or("").trim().to_string();
    let id = match b["id"].as_str().filter(|s| !s.is_empty()) {
        Some(id) if id.starts_with("custom.") => id.to_string(),
        Some(_) => return Err("Встроенные записи не меняются — их можно только скрыть".into()),
        None => format!("custom.{:x}", crate::util::now_millis()),
    };
    let entry = Entry { id: id.clone(), category, sub: b["sub"].as_str().unwrap_or("").trim().to_string(), pattern, description, risk, source: source.into() };
    if seeded().iter().any(|s| s.pattern == entry.pattern) {
        return Err(format!("{} уже есть в библиотеке", entry.pattern));
    }
    let saved = entry.clone();
    update_store(data_dir, move |s| {
        if !s[LIVE_TOP].is_object() {
            s[LIVE_TOP] = json!({ "custom": [], "hidden": [] });
        }
        if !s[LIVE_TOP]["custom"].is_array() {
            s[LIVE_TOP]["custom"] = json!([]);
        }
        let list = s[LIVE_TOP]["custom"].as_array_mut().expect("массив");
        if list.iter().any(|x| x["pattern"].as_str() == Some(&entry.pattern) && x["id"].as_str() != Some(&id)) {
            return Err(format!("{} уже есть в библиотеке", entry.pattern));
        }
        let v = serde_json::to_value(&entry).map_err(|e| e.to_string())?;
        match list.iter_mut().find(|x| x["id"].as_str() == Some(&id)) {
            Some(x) => *x = v,
            None => list.push(v),
        }
        Ok(())
    })?;
    Ok(saved)
}

/// Удалить свою запись (из разрешений проектов — тоже) или скрыть/показать встроенную.
pub fn remove_or_hide(data_dir: &Path, id: &str, hide: Option<bool>) -> Result<(), String> {
    update_store(data_dir, |s| {
        if !s[LIVE_TOP].is_object() {
            s[LIVE_TOP] = json!({ "custom": [], "hidden": [] });
        }
        match hide {
            None => {
                if !id.starts_with("custom.") {
                    return Err("Встроенную запись удалить нельзя — только скрыть".into());
                }
                if let Some(a) = s[LIVE_TOP]["custom"].as_array_mut() {
                    a.retain(|x| x["id"].as_str() != Some(id));
                }
                for p in s["projects"].as_array_mut().into_iter().flatten() {
                    if let Some(a) = p[LIVE_PROJECT]["allow"].as_array_mut() {
                        a.retain(|x| x.as_str() != Some(id));
                    }
                }
            }
            Some(h) => {
                let mut list: Vec<Value> = s[LIVE_TOP]["hidden"].as_array().cloned().unwrap_or_default();
                list.retain(|x| x.as_str() != Some(id));
                if h {
                    list.push(json!(id));
                }
                s[LIVE_TOP]["hidden"] = Value::Array(list);
            }
        }
        Ok(())
    })
    .map(|_| ())
}
