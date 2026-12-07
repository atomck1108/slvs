use super::*;

// ---------- API ----------

#[derive(serde::Deserialize, Default)]
struct RescanQuery {
    rescan: Option<String>,
}

/// Карточка «Правила проекта»: по репозиториям — найденное, действующее и откуда.
pub fn view(desk: &Desk, pid: &str, rescan: bool) -> Value {
    let entry = entry_of(desk, pid);
    let Some(ctx) = super::super::project_ctx(&desk.config(), pid) else { return json!({ "repos": [] }) };
    let repos: Vec<Value> = ctx
        .repos
        .iter()
        .map(|(name, path)| {
            let found = discover(Path::new(path), rescan);
            let r = effective_with(&entry, name, &found);
            let reviewed = &entry[STATE_KEY]["reviewed"][name];
            json!({
                "name": name,
                "path": path,
                "files": found.files,
                "found": found.rules,
                "effective": r.fields,
                "any": r.any,
                "gate": r.gate,
                "gateSet": r.gate_set,
                "owner": entry[LIVE_KEY]["repos"][name],
                "curator": entry[STATE_KEY]["curator"][name],
                "reviewedAt": reviewed["at"],
                "reviewedBy": reviewed["by"],
                "pending": !entry[STATE_KEY]["pending"][name].is_null(),
            })
        })
        .collect();
    json!({
        "repos": repos,
        "fields": FIELDS,
        "project": entry[LIVE_KEY]["project"],
        "gate": entry[LIVE_KEY]["gate"],
        "reviewModel": entry[super::super::rules_review::REVIEW_KEY]["model"],
    })
}

async fn route_get(State(desk): State<AppState>, AxPath(pid): AxPath<String>, Query(q): Query<RescanQuery>) -> Result<HttpResponse, ApiError> {
    if !super::super::native(&desk.config(), &pid) {
        return Err(ApiError::new(404, "У проекта нет своей доски"));
    }
    let rescan = q.rescan.is_some_and(|v| v != "0");
    Ok(Json(view(&desk, &pid, rescan)).into_response())
}

/// `POST …/conventions/review/:repo` — «Проверить заново»: куратор перечитает правила репозитория.
async fn route_review(State(desk): State<AppState>, AxPath((pid, repo)): AxPath<(String, String)>) -> Result<HttpResponse, ApiError> {
    if !super::super::native(&desk.config(), &pid) {
        return Err(ApiError::new(404, "У проекта нет своей доски"));
    }
    super::super::rules_review::request_again(&desk, &pid, &repo).map_err(|e| ApiError::new(400, e))?;
    let (d, p) = (desk.clone(), pid.clone());
    tokio::spawn(async move { super::super::rules_review::check(&d, &p, "владелец: «Проверить заново»").await });
    Ok(Json(view(&desk, &pid, true)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/conventions", get(route_get)).route("/api/p/{pid}/board/conventions/review/{repo}", post(route_review))
}
