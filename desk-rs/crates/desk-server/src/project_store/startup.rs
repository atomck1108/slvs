use super::*;

/// Первая установка на чистой машине: нет хранилища (проверено выше), сессий, личного конфига, и основной
/// слой — встроенный конфиг (папка панели совпадает с DATA_DIR или в ней нет `desk.config.json`: упакованное
/// приложение). Установка владельца из клона (`workspaCE/desk.config.json`) или с историей чатов сюда не
/// попадает — её проекты переносятся из конфига, как раньше.
fn is_clean_start(paths: &Paths) -> bool {
    let (data, root) = (&paths.data_dir, &paths.desk_root);
    let embedded_base = *root == *data || !root.join("desk.config.json").is_file();
    embedded_base
        && !data.join("sessions.json").exists()
        && !data.join("claude/sessions.json").exists()
        && !data.join("desk.config.json").exists()
        && !root.join("desk.config.local.json").exists()
}

/// Установка чистая: первый старт или хранилище, созданное чистым стартом (не перенесённое из конфига —
/// у него нет `migratedAt`). Тогда основной слой — `CLEAN_CONFIG`, а не встроенный конфиг владельца.
pub fn clean_install(paths: &Paths) -> bool {
    match read_store(&paths.data_dir) {
        Some(store) => store.get("migratedAt").is_none() && store.get("createdAt").is_some(),
        None => !store_file(&paths.data_dir).exists() && is_clean_start(paths),
    }
}

/// Id единственного пустого проекта, когда панель поставлена не из git-клона.
pub const EMPTY_PROJECT_ID: &str = "my-project";

/// Хранилище чистого старта: проект S.L.V.S. (если есть клон установки), иначе пустой «Мой проект».
fn clean_store(paths: &Paths, env: &dyn Env) -> Value {
    let mut store = json!({
        "version": 1,
        "createdAt": crate::util::iso_now(),
        "projects": [],
    });
    crate::board::selfproj::ensure_default(&paths.data_dir, &mut store);
    if store["projects"].as_array().is_none_or(|a| a.is_empty()) {
        store["projects"] = json!([{
            "id": EMPTY_PROJECT_ID,
            // Чистый старт: настройки языка ещё нет — язык системы.
            "name": crate::i18n::resolve(None, env).tr("Мой проект", "My project"),
            "git": "ask",
            "autonomy": "ask",
            "claude": { "cwd": config::path_string(&env.home()) },
        }]);
    }
    store
}

/// Хранилище для сборки конфига: есть — читается, нет — переносится из прежнего конфига (один раз).
/// Не вышло — `None`: панель работает по старому конфигу, как раньше.
pub fn load_or_migrate(paths: &Paths, merged: &Value, env: &dyn Env) -> Option<StoreInput> {
    if let Some(mut store) = read_store(&paths.data_dir) {
        let mut projects = take_projects(&mut store);
        let mut log = upgrade(&mut projects, merged, env, &paths.desk_root);
        store["projects"] = Value::Array(projects);
        if crate::board::selfproj::ensure_default(&paths.data_dir, &mut store) {
            log.push("проект S.L.V.S. — по умолчанию".into());
        }
        if !log.is_empty() {
            match save_store(&paths.data_dir, &store) {
                Ok(()) => log.iter().for_each(|l| tracing::info!("настройки проектов: {l}")),
                Err(e) => tracing::error!("Не записать починку настроек проектов в {}: {e:#}", paths.data_dir.display()),
            }
        }
        return Some(StoreInput { projects: take_projects(&mut store), secrets: read_secrets(&paths.data_dir) });
    }
    if store_file(&paths.data_dir).exists() {
        tracing::error!("{} не читается — проекты из прежнего конфига", store_file(&paths.data_dir).display());
        return None;
    }
    let migrated = if is_clean_start(paths) {
        tracing::info!("Первая установка: проекты из встроенного конфига не переносятся");
        Ok((clean_store(paths, env), json!({})))
    } else {
        migrate(merged, env, &paths.desk_root)
    };
    match migrated {
        Ok((mut store, secrets)) => {
            crate::board::selfproj::ensure_default(&paths.data_dir, &mut store);
            let mut all = read_secrets(&paths.data_dir);
            merge_new_secrets(&mut all, &secrets);
            if let Err(e) = save_secrets(&paths.data_dir, &all).and_then(|_| save_store(&paths.data_dir, &store)) {
                tracing::error!("Не записать настройки проектов в {}: {e:#}", paths.data_dir.display());
                return None;
            }
            tracing::info!("Настройки проектов перенесены из конфига в {}", store_file(&paths.data_dir).display());
            Some(StoreInput { projects: take_projects(&mut store), secrets: all })
        }
        Err(e) => {
            tracing::error!("Перенос настроек проектов не удался: {e:#}");
            None
        }
    }
}
