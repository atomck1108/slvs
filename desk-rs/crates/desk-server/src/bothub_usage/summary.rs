use super::*;

// ---------- сводка ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub requests: u64,
    pub cost: f64,
    /// Сколько запросов вернули `cost`.
    pub with_cost: u64,
    pub caps: f64,
    /// Сколько запросов вернули капсы.
    pub with_caps: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl Totals {
    fn add(&mut self, r: &UsageRecord) {
        self.requests += 1;
        if let Some(c) = r.cost {
            self.cost += c;
            self.with_cost += 1;
        }
        if let Some(c) = r.caps {
            self.caps += c;
            self.with_caps += 1;
        }
        self.prompt_tokens += r.prompt_tokens.unwrap_or(0);
        self.completion_tokens += r.completion_tokens.unwrap_or(0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    /// id проекта или модель; пусто — не определено.
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    /// Баланс в капсах (`subscription.balance`).
    pub caps: Option<f64>,
    pub error: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub cost_label: String,
    pub caps_label: String,
    pub model_prefix: String,
    pub relay_path: String,
    pub data_dir: String,
    pub today: Totals,
    pub week: Totals,
    pub month: Totals,
    /// За 30 дней.
    pub by_project: Vec<Group>,
    pub by_model: Vec<Group>,
    /// Последние запросы, свежие первыми.
    pub recent: Vec<UsageRecord>,
    pub last_at: Option<String>,
    pub balance: Option<Balance>,
    /// Порог `minBalance` (капсы).
    pub min_balance: Option<u64>,
    /// Баланс относительно порога.
    pub balance_level: Option<crate::provider_health::BalanceLevel>,
    /// Отметка «BotHub исчерпан».
    pub exhausted: Option<crate::claude_api::ProviderExhausted>,
}

fn sort_groups(map: BTreeMap<String, Totals>, label: impl Fn(&str) -> String) -> Vec<Group> {
    let mut out: Vec<Group> = map.into_iter().map(|(key, totals)| Group { label: label(&key), key, totals }).collect();
    out.sort_by(|a, b| {
        b.totals
            .caps
            .total_cmp(&a.totals.caps)
            .then(b.totals.cost.total_cmp(&a.totals.cost))
            .then(b.totals.requests.cmp(&a.totals.requests))
            .then(a.key.cmp(&b.key))
    });
    out
}

/// Итоги: сегодня (по местному календарю `tz`), 7 и 30 дней, по проектам и моделям за 30 дней,
/// последние `recent` запросов.
pub fn summarize(records: &[UsageRecord], now: DateTime<Utc>, tz: FixedOffset, project_names: &HashMap<String, String>, recent: usize) -> (Totals, Totals, Totals, Vec<Group>, Vec<Group>, Vec<UsageRecord>) {
    let today = now.with_timezone(&tz).date_naive();
    let week = now - chrono::Duration::days(7);
    let month = now - chrono::Duration::days(30);
    let (mut t, mut w, mut m) = (Totals::default(), Totals::default(), Totals::default());
    let mut by_project: BTreeMap<String, Totals> = BTreeMap::new();
    let mut by_model: BTreeMap<String, Totals> = BTreeMap::new();
    for r in records {
        let Some(ts) = parse_ts(&r.ts) else { continue };
        if ts > now || ts <= month {
            continue;
        }
        m.add(r);
        by_project.entry(r.project.clone().unwrap_or_default()).or_default().add(r);
        by_model.entry(r.model.clone().or_else(|| r.upstream_model.clone()).unwrap_or_default()).or_default().add(r);
        if ts > week {
            w.add(r);
        }
        if ts.with_timezone(&tz).date_naive() == today {
            t.add(r);
        }
    }
    let projects = sort_groups(by_project, |k| {
        if k.is_empty() {
            "не определено".into()
        } else {
            project_names.get(k).cloned().unwrap_or_else(|| k.to_string())
        }
    });
    let models = sort_groups(by_model, |k| if k.is_empty() { "без модели".into() } else { k.to_string() });
    let last: Vec<UsageRecord> = records.iter().rev().take(recent).cloned().collect();
    (t, w, m, projects, models, last)
}
