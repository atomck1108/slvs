//! Уведомления «Ждут решения» на рабочем столе: одно на каждый запрос разрешения из любой
//! сессии, с кнопками «Разрешить» / «Отклонить» и «Открыть» по щелчку.
//!
//! * Источник — сервер панели (свой или уже запущенный): `GET /api/approvals` и события
//!   `approval-new` / `approval-resolved` из `/api/events` (SSE). После переподключения список
//!   сверяется заново.
//! * Решение — `POST /api/approvals/:id/decide` с `by: "pc"`: первый ответ (здесь, в чате, на
//!   телефоне) решает, остальные получают `already` и ничего не меняют. Опоздавшее нажатие
//!   показывает короткое «Уже решено на телефоне».
//! * Решили где угодно — уведомление закрывается (`CloseNotification`).
//! * Уведомление `critical` без срока: KDE Plasma держит такие, пока по ним не нажмут.
//! * Больше 5 запросов сразу — ещё сводное «N запросов ждут» с «Открыть».
//! * Режим — `notifications.approvals.pc` в `desk.config.json`: `always` (по умолчанию),
//!   `when_hidden` (не показывать, пока окно панели на экране и в фокусе), `off`.
//!
//! Слой D-Bus (`org.freedesktop.Notifications`, zbus) спрятан за [`Notifier`], логика —
//! в [`Tracker`], её тесты идут с поддельным уведомителем.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use desk_server::i18n::Lang;
use serde_json::Value;
use tokio::sync::mpsc;

/// С какого числа ждущих запросов показывать ещё и сводное уведомление.
pub const SUMMARY_FROM: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: String,
    pub session_id: String,
    #[serde(default)]
    pub session_title: String,
    pub project_name: String,
    pub tool_name: String,
    /// «Claude», «OpenAI», «Gemini»… — по модели сессии; у старого сервера поля нет.
    #[serde(default)]
    pub agent: String,
    /// `tool` — можно ответить кнопкой; `question`, `plan` — только «Открыть».
    pub kind: String,
    pub summary: String,
    pub url: String,
    pub state: String,
}

impl Approval {
    fn agent_name(&self) -> &str {
        if self.agent.is_empty() {
            "Claude"
        } else {
            &self.agent
        }
    }

    fn title(&self) -> String {
        let p = &self.project_name;
        match (self.kind.as_str(), crate::lang()) {
            ("question", Lang::Ru) => format!("{p}: {} спрашивает", self.agent_name()),
            ("question", Lang::En) => format!("{p}: {} asks", self.agent_name()),
            ("plan", Lang::Ru) => format!("{p}: план на одобрение"),
            ("plan", Lang::En) => format!("{p}: plan for approval"),
            (_, Lang::Ru) => format!("{p}: разрешить {}?", self.tool_name),
            (_, Lang::En) => format!("{p}: allow {}?", self.tool_name),
        }
    }

    fn body(&self) -> String {
        let summary: String = self.summary.chars().take(400).collect();
        let summary = escape_markup(&summary);
        if self.session_title.is_empty() {
            summary
        } else {
            format!("{summary}\n<i>{}</i>", escape_markup(&self.session_title))
        }
    }
}

/// Тело уведомления может понимать разметку (`body-markup`): `<`, `>` и `&` из команды экранируем.
fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Режим `notifications.approvals.pc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PcMode {
    #[default]
    Always,
    WhenHidden,
    Off,
}

/// Уведомление рабочего стола.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub summary: String,
    pub body: String,
    /// Пары «ключ, подпись»; `default` — щелчок по самому уведомлению.
    pub actions: Vec<(String, String)>,
    /// Висит до действия (`urgency: critical`, без срока) или исчезает само.
    pub sticky: bool,
    /// Заменить уже показанное (то же id).
    pub replaces: Option<u32>,
}

/// Что произошло с уведомлением.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteEvent {
    Action { id: u32, key: String },
    Closed { id: u32 },
}

/// Сервер уведомлений рабочего стола (D-Bus) — в тестах поддельный.
#[async_trait]
pub trait Notifier: Send + Sync {
    async fn show(&self, note: &Note) -> anyhow::Result<u32>;
    async fn close(&self, id: u32);
}

/// Ответ `POST /api/approvals/:id/decide`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecideReply {
    pub already: bool,
    pub state: String,
    pub by: Option<String>,
}

/// Сервер панели и окно.
#[async_trait]
pub trait Desk: Send + Sync {
    async fn decide(&self, id: &str, decision: &str) -> anyhow::Result<DecideReply>;
    /// Показать окно и открыть хэш-маршрут (`#/…?session=<id>`).
    fn open(&self, url: &str);
    /// Окно панели на экране и в фокусе (режим `when_hidden`).
    fn window_active(&self) -> bool;
}

/// Что делать с уведомлениями: по событиям сервера и нажатиям.
pub struct Tracker {
    notifier: Arc<dyn Notifier>,
    desk: Arc<dyn Desk>,
    pub mode: PcMode,
    /// Ждущие запросы по порядку появления.
    pending: BTreeMap<u64, Approval>,
    seq: u64,
    /// id запроса → id уведомления.
    shown: HashMap<String, u32>,
    summary: Option<u32>,
    /// Короткие «Уже решено…» — их id, чтобы их нажатия ничего не делали.
    transient: Vec<u32>,
}

fn by_label(by: Option<&str>) -> &'static str {
    let lang = crate::lang();
    match by {
        Some("pc") => lang.tr("на ПК", "on the PC"),
        Some("phone") => lang.tr("на телефоне", "on the phone"),
        Some("ui") => lang.tr("в панели", "in the panel"),
        Some("chat") => lang.tr("в чате", "in the chat"),
        _ => "",
    }
}

impl Tracker {
    /// Уведомление для сведения (исчезает само, щелчок открывает «Лимиты»); `off` — не показывать.
    pub async fn info(&mut self, title: String, body: String) {
        if self.mode == PcMode::Off {
            return;
        }
        let note = Note { summary: title, body: escape_markup(&body), actions: vec![], sticky: false, replaces: None };
        if let Ok(id) = self.notifier.show(&note).await {
            self.transient.push(id);
        }
    }

    pub fn new(notifier: Arc<dyn Notifier>, desk: Arc<dyn Desk>, mode: PcMode) -> Tracker {
        Tracker { notifier, desk, mode, pending: BTreeMap::new(), seq: 0, shown: HashMap::new(), summary: None, transient: Vec::new() }
    }

    #[cfg(test)]
    pub fn shown_count(&self) -> usize {
        self.shown.len()
    }

    fn approval_note(a: &Approval) -> Note {
        let lang = crate::lang();
        let open = lang.tr("Открыть", "Open");
        let mut actions = vec![("default".to_string(), open.to_string())];
        if a.kind == "tool" {
            actions.push(("allow".into(), lang.tr("Разрешить", "Allow").into()));
            actions.push(("deny".into(), lang.tr("Отклонить", "Deny").into()));
        } else {
            actions.push(("open".into(), open.into()));
        }
        Note { summary: a.title(), body: a.body(), actions, sticky: true, replaces: None }
    }

    fn by_note(&self, note_id: u32) -> Option<String> {
        self.shown.iter().find(|(_, n)| **n == note_id).map(|(a, _)| a.clone())
    }

    fn get(&self, id: &str) -> Option<&Approval> {
        self.pending.values().find(|a| a.id == id)
    }

    /// Новый запрос.
    pub async fn added(&mut self, a: Approval) {
        if a.state != "pending" || self.get(&a.id).is_some() {
            return;
        }
        self.seq += 1;
        self.pending.insert(self.seq, a.clone());
        let skip = match self.mode {
            PcMode::Off => true,
            PcMode::WhenHidden => self.desk.window_active(),
            PcMode::Always => false,
        };
        if !skip {
            match self.notifier.show(&Self::approval_note(&a)).await {
                Ok(n) => {
                    self.shown.insert(a.id.clone(), n);
                }
                Err(e) => tracing::warn!("уведомление не показано: {e:#}"),
            }
        }
        self.sync_summary().await;
    }

    /// Запрос решён (где угодно) или истёк: уведомление закрывается.
    pub async fn resolved(&mut self, id: &str) {
        self.pending.retain(|_, a| a.id != id);
        if let Some(n) = self.shown.remove(id) {
            self.notifier.close(n).await;
        }
        self.sync_summary().await;
    }

    /// Сверка со списком сервера (старт, переподключение).
    pub async fn reconcile(&mut self, list: Vec<Approval>) {
        let gone: Vec<String> = self.pending.values().filter(|a| !list.iter().any(|b| b.id == a.id)).map(|a| a.id.clone()).collect();
        for id in gone {
            self.resolved(&id).await;
        }
        for a in list {
            self.added(a).await;
        }
    }

    async fn sync_summary(&mut self) {
        let n = self.pending.len();
        if n >= SUMMARY_FROM && self.mode != PcMode::Off {
            let lang = crate::lang();
            let open = lang.tr("Открыть", "Open");
            let note = Note {
                summary: match lang {
                    Lang::Ru => format!("{n} запросов ждут решения"),
                    Lang::En => format!("{n} requests awaiting a decision"),
                },
                body: lang.tr("Агенты ждут ответа в нескольких сессиях", "Agents are waiting for answers in several sessions").into(),
                actions: vec![("default".into(), open.into()), ("open".into(), open.into())],
                sticky: true,
                replaces: self.summary,
            };
            match self.notifier.show(&note).await {
                Ok(id) => self.summary = Some(id),
                Err(e) => tracing::warn!("сводное уведомление: {e:#}"),
            }
        } else if let Some(id) = self.summary.take() {
            self.notifier.close(id).await;
        }
    }

    /// Нажатие или закрытие уведомления.
    pub async fn on_note(&mut self, event: NoteEvent) {
        match event {
            NoteEvent::Closed { id } => {
                // Закрыли крестиком — больше не показываем (запрос остаётся в «Ждут решения»).
                if let Some(a) = self.by_note(id) {
                    self.shown.remove(&a);
                }
                if self.summary == Some(id) {
                    self.summary = None;
                }
                self.transient.retain(|t| *t != id);
            }
            NoteEvent::Action { id, key } => {
                if self.transient.contains(&id) {
                    return;
                }
                if self.summary == Some(id) {
                    // Просто показать окно: «Ждут решения» — в верхней панели.
                    self.desk.open("");
                    return;
                }
                let Some(approval_id) = self.by_note(id) else { return };
                let Some(a) = self.get(&approval_id).cloned() else { return };
                match key.as_str() {
                    "allow" | "deny" if a.kind == "tool" => self.decide(&a, &key, id).await,
                    _ => self.desk.open(&a.url),
                }
            }
        }
    }

    async fn decide(&mut self, a: &Approval, decision: &str, note_id: u32) {
        self.shown.remove(&a.id);
        let reply = self.desk.decide(&a.id, decision).await;
        let lang = crate::lang();
        let text = match &reply {
            Ok(r) if !r.already => None,
            Ok(r) if r.state == "expired" => Some(lang.tr("Запрос уже не ждёт", "The request is no longer waiting").to_string()),
            Ok(r) => Some(format!("{} {}", lang.tr("Уже решено", "Already decided"), by_label(r.by.as_deref())).trim().to_string()),
            Err(e) => Some(match lang {
                Lang::Ru => format!("Не получилось ответить: {e:#}"),
                Lang::En => format!("Could not answer: {e:#}"),
            }),
        };
        // Уведомление закрывается после нажатия само (resident=false); закрываем и явно.
        self.notifier.close(note_id).await;
        if reply.as_ref().is_ok_and(|r| !r.already || r.state != "pending") {
            self.pending.retain(|_, p| p.id != a.id);
            self.sync_summary().await;
        }
        if let Some(text) = text {
            let note = Note { summary: text, body: escape_markup(&a.summary), actions: vec![], sticky: false, replaces: None };
            if let Ok(id) = self.notifier.show(&note).await {
                self.transient.push(id);
            }
        }
    }
}

// ---------- сервер панели по HTTP ----------

/// Окно и сервер панели для [`Tracker`].
pub struct HttpDesk {
    pub base: String,
    pub http: reqwest::Client,
    pub open: Box<dyn Fn(&str) + Send + Sync>,
    pub active: Box<dyn Fn() -> bool + Send + Sync>,
}

#[async_trait]
impl Desk for HttpDesk {
    async fn decide(&self, id: &str, decision: &str) -> anyhow::Result<DecideReply> {
        let res = self
            .http
            .post(format!("{}/api/approvals/{id}/decide", self.base))
            .json(&serde_json::json!({ "decision": decision, "by": "pc" }))
            .timeout(Duration::from_secs(10))
            .send()
            .await?;
        let status = res.status();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            anyhow::bail!("{}", v["error"].as_str().unwrap_or(status.as_str()));
        }
        Ok(serde_json::from_value(v)?)
    }
    fn open(&self, url: &str) {
        (self.open)(url)
    }
    fn window_active(&self) -> bool {
        (self.active)()
    }
}

#[derive(Deserialize)]
struct ListReply {
    approvals: Vec<Approval>,
    #[serde(default)]
    settings: Option<Value>,
}

/// События `/api/events`, которые нужны уведомлениям.
#[derive(Debug)]
enum ServerEvent {
    New(Box<Approval>),
    Resolved(String),
    Connected,
    /// Сообщение без кнопок: остановка Claude на пороге лимита и сброс (`claude-stop`).
    Info { title: String, body: String },
}

/// SSE `/api/events`: строки `data: <json>`; при обрыве — переподключение через 3 с.
async fn pump_events(base: String, http: reqwest::Client, tx: mpsc::UnboundedSender<ServerEvent>) {
    use futures::StreamExt;
    loop {
        if let Ok(res) = http.get(format!("{base}/api/events")).send().await {
            if res.status().is_success() {
                if tx.send(ServerEvent::Connected).is_err() {
                    return;
                }
                let mut stream = res.bytes_stream();
                let mut buf = String::new();
                while let Some(Ok(chunk)) = stream.next().await {
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(pos) = buf.find('\n') {
                        let line = buf[..pos].trim_end_matches('\r').to_string();
                        buf.drain(..=pos);
                        let Some(data) = line.strip_prefix("data:") else { continue };
                        let Ok(v) = serde_json::from_str::<Value>(data.trim()) else { continue };
                        let ev = match v["type"].as_str() {
                            Some("approval-new") => serde_json::from_value(v["approval"].clone()).ok().map(|a| ServerEvent::New(Box::new(a))),
                            Some("approval-resolved") => v["id"].as_str().map(|s| ServerEvent::Resolved(s.to_string())),
                            Some("claude-stop" | "model-failover") => v["notice"]["title"].as_str().map(|t| ServerEvent::Info {
                                title: t.to_string(),
                                body: v["notice"]["body"].as_str().unwrap_or_default().to_string(),
                            }),
                            _ => None,
                        };
                        if let Some(ev) = ev {
                            if tx.send(ev).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// Запустить уведомления: `base` — адрес сервера панели (`http://127.0.0.1:4317`).
pub fn spawn(base: String, notifier: Arc<dyn Notifier>, notes: mpsc::UnboundedReceiver<NoteEvent>, desk: HttpDesk) {
    let http = desk.http.clone();
    let desk: Arc<dyn Desk> = Arc::new(desk);
    tauri::async_runtime::spawn(run(base, http, notifier, notes, desk));
}

async fn run(
    base: String,
    http: reqwest::Client,
    notifier: Arc<dyn Notifier>,
    mut notes: mpsc::UnboundedReceiver<NoteEvent>,
    desk: Arc<dyn Desk>,
) {
    let (tx, mut events) = mpsc::unbounded_channel();
    tokio::spawn(pump_events(base.clone(), http.clone(), tx));
    let mut tracker = Tracker::new(notifier, desk, PcMode::Always);
    loop {
        tokio::select! {
            Some(ev) = events.recv() => match ev {
                ServerEvent::Connected => {
                    // Список и режим — с сервера: так работает и с уже запущенной панелью.
                    match http.get(format!("{base}/api/approvals")).send().await {
                        Ok(res) => match res.json::<ListReply>().await {
                            Ok(list) => {
                                if let Some(mode) = list.settings.and_then(|s| serde_json::from_value(s["pc"].clone()).ok()) {
                                    tracker.mode = mode;
                                }
                                tracker.reconcile(list.approvals).await;
                            }
                            Err(e) => tracing::debug!("/api/approvals: {e}"),
                        },
                        Err(e) => tracing::debug!("/api/approvals: {e}"),
                    }
                }
                ServerEvent::New(a) => tracker.added(*a).await,
                ServerEvent::Resolved(id) => tracker.resolved(&id).await,
                ServerEvent::Info { title, body } => tracker.info(title, body).await,
            },
            Some(ev) = notes.recv() => tracker.on_note(ev).await,
            else => break,
        }
    }
}

/// Подключить уведомления к окну: `url` — адрес панели, который открыло окно.
#[cfg(target_os = "linux")]
pub fn start(app: &tauri::AppHandle, url: &url::Url) {
    use tauri::Manager;
    let port = url.port_or_known_default().unwrap_or(4317);
    let base = format!("http://127.0.0.1:{port}");
    let (open_app, active_app) = (app.clone(), app.clone());
    let open = move |hash: &str| {
        let app = open_app.clone();
        let hash = hash.to_string();
        let _ = open_app.run_on_main_thread(move || {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
                if !hash.is_empty() {
                    let _ = w.eval(format!("location.hash = {}", serde_json::Value::from(hash)));
                }
            }
        });
    };
    let active = move || {
        active_app
            .get_webview_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
    };
    let icon = dirs::home_dir()
        .map(|h| h.join(".local/share/icons/hicolor/512x512/apps/slvs.png"))
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "dialog-question".into());
    tauri::async_runtime::spawn(async move {
        match dbus::DbusNotifier::connect(icon).await {
            Ok((notifier, notes)) => {
                let desk = HttpDesk { base: base.clone(), http: reqwest::Client::new(), open: Box::new(open), active: Box::new(active) };
                spawn(base, Arc::new(notifier), notes, desk);
            }
            Err(e) => tracing::warn!("Уведомления рабочего стола недоступны (D-Bus): {e:#}"),
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn start(_app: &tauri::AppHandle, _url: &url::Url) {}

// ---------- D-Bus: org.freedesktop.Notifications ----------

#[cfg(target_os = "linux")]
pub mod dbus {
    use std::collections::HashMap;

    use async_trait::async_trait;
    use futures::StreamExt;
    use tokio::sync::mpsc;
    use zbus::zvariant::Value;

    use super::{Note, NoteEvent, Notifier};

    #[zbus::proxy(
        interface = "org.freedesktop.Notifications",
        default_service = "org.freedesktop.Notifications",
        default_path = "/org/freedesktop/Notifications"
    )]
    pub trait Notifications {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            app_name: &str,
            replaces_id: u32,
            app_icon: &str,
            summary: &str,
            body: &str,
            actions: &[&str],
            hints: HashMap<&str, Value<'_>>,
            expire_timeout: i32,
        ) -> zbus::Result<u32>;
        fn close_notification(&self, id: u32) -> zbus::Result<()>;
        #[zbus(signal)]
        fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
        #[zbus(signal)]
        fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
    }

    /// Уведомления через сессионную шину. Нажатия и закрытия приходят в канал.
    pub struct DbusNotifier {
        proxy: NotificationsProxy<'static>,
        icon: String,
    }

    impl DbusNotifier {
        /// Подключиться к шине и подписаться на сигналы. `icon` — путь к значку или имя темы.
        pub async fn connect(icon: String) -> anyhow::Result<(DbusNotifier, mpsc::UnboundedReceiver<NoteEvent>)> {
            let conn = zbus::Connection::session().await?;
            let proxy = NotificationsProxy::new(&conn).await?;
            let (tx, rx) = mpsc::unbounded_channel();
            let mut invoked = proxy.receive_action_invoked().await?;
            let mut closed = proxy.receive_notification_closed().await?;
            let tx2 = tx.clone();
            tokio::spawn(async move {
                while let Some(sig) = invoked.next().await {
                    if let Ok(a) = sig.args() {
                        if tx.send(NoteEvent::Action { id: a.id, key: a.action_key.clone() }).is_err() {
                            break;
                        }
                    }
                }
            });
            tokio::spawn(async move {
                while let Some(sig) = closed.next().await {
                    if let Ok(a) = sig.args() {
                        if tx2.send(NoteEvent::Closed { id: a.id }).is_err() {
                            break;
                        }
                    }
                }
            });
            Ok((DbusNotifier { proxy, icon }, rx))
        }
    }

    #[async_trait]
    impl Notifier for DbusNotifier {
        async fn show(&self, note: &Note) -> anyhow::Result<u32> {
            let actions: Vec<&str> = note.actions.iter().flat_map(|(k, l)| [k.as_str(), l.as_str()]).collect();
            let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
            // critical: KDE и GNOME не убирают такое уведомление сами; resident=false — закрыть после действия.
            hints.insert("urgency", Value::U8(if note.sticky { 2 } else { 1 }));
            hints.insert("resident", Value::Bool(false));
            hints.insert("desktop-entry", Value::from("slvs"));
            if !note.sticky {
                hints.insert("transient", Value::Bool(true));
            }
            let timeout = if note.sticky { 0 } else { 5000 };
            let id = self
                .proxy
                .notify("S.L.V.S.", note.replaces.unwrap_or(0), &self.icon, &note.summary, &note.body, &actions, hints, timeout)
                .await?;
            Ok(id)
        }

        async fn close(&self, id: u32) {
            if let Err(e) = self.proxy.close_notification(id).await {
                tracing::debug!("CloseNotification {id}: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeNotifier {
        next: Mutex<u32>,
        shown: Mutex<Vec<(u32, Note)>>,
        closed: Mutex<Vec<u32>>,
    }

    #[async_trait]
    impl Notifier for FakeNotifier {
        async fn show(&self, note: &Note) -> anyhow::Result<u32> {
            let mut n = self.next.lock().unwrap();
            let id = note.replaces.unwrap_or_else(|| {
                *n += 1;
                *n
            });
            self.shown.lock().unwrap().push((id, note.clone()));
            Ok(id)
        }
        async fn close(&self, id: u32) {
            self.closed.lock().unwrap().push(id);
        }
    }

    #[derive(Default)]
    struct FakeDesk {
        decided: Mutex<Vec<(String, String)>>,
        opened: Mutex<Vec<String>>,
        reply: Mutex<Option<DecideReply>>,
        active: bool,
    }

    #[async_trait]
    impl Desk for FakeDesk {
        async fn decide(&self, id: &str, decision: &str) -> anyhow::Result<DecideReply> {
            self.decided.lock().unwrap().push((id.into(), decision.into()));
            Ok(self.reply.lock().unwrap().clone().unwrap_or(DecideReply { already: false, state: "allowed".into(), by: Some("pc".into()) }))
        }
        fn open(&self, url: &str) {
            self.opened.lock().unwrap().push(url.into());
        }
        fn window_active(&self) -> bool {
            self.active
        }
    }

    fn approval(id: &str, kind: &str) -> Approval {
        Approval {
            id: id.into(),
            session_id: "s".into(),
            session_title: "Gearsmiths · bug:3".into(),
            project_name: "Gearsmiths".into(),
            tool_name: if kind == "tool" { "Bash".into() } else { "AskUserQuestion".into() },
            agent: String::new(),
            kind: kind.into(),
            summary: "git push <origin> && echo".into(),
            url: format!("#/p/gearsmiths?session={id}"),
            state: "pending".into(),
        }
    }

    fn setup(mode: PcMode, active: bool) -> (Arc<FakeNotifier>, Arc<FakeDesk>, Tracker) {
        let n = Arc::new(FakeNotifier::default());
        let d = Arc::new(FakeDesk { active, ..Default::default() });
        let t = Tracker::new(n.clone(), d.clone(), mode);
        (n, d, t)
    }

    #[tokio::test]
    async fn shows_sticky_note_and_decides_once() {
        let (n, d, mut t) = setup(PcMode::Always, true);
        t.added(approval("a1", "tool")).await;
        t.added(approval("a1", "tool")).await;
        let shown = n.shown.lock().unwrap().clone();
        assert_eq!(shown.len(), 1, "одно уведомление на запрос");
        let (id, note) = &shown[0];
        assert_eq!(note.summary, "Gearsmiths: разрешить Bash?");
        assert_eq!(note.body, "git push &lt;origin&gt; &amp;&amp; echo\n<i>Gearsmiths · bug:3</i>");
        assert!(note.sticky);
        let keys: Vec<&str> = note.actions.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["default", "allow", "deny"]);
        t.on_note(NoteEvent::Action { id: *id, key: "allow".into() }).await;
        assert_eq!(d.decided.lock().unwrap().clone(), [("a1".to_string(), "allow".to_string())]);
        assert!(n.closed.lock().unwrap().contains(id));
        // Повторное нажатие (KDE иногда шлёт дважды) — уже ничего.
        t.on_note(NoteEvent::Action { id: *id, key: "allow".into() }).await;
        assert_eq!(d.decided.lock().unwrap().len(), 1);
        // Сервер подтверждает решение — закрывать уже нечего.
        t.resolved("a1").await;
        assert_eq!(t.shown_count(), 0);
    }

    #[tokio::test]
    async fn claude_stop_info_note() {
        let (n, d, mut t) = setup(PcMode::Always, true);
        t.info("Лимит Claude 95 % — остановлено до 14:00".into(), "чаты <продолжатся>".into()).await;
        let shown = n.shown.lock().unwrap().clone();
        assert_eq!(shown.len(), 1);
        assert!(!shown[0].1.sticky && shown[0].1.actions.is_empty());
        assert_eq!(shown[0].1.body, "чаты &lt;продолжатся&gt;");
        t.on_note(NoteEvent::Action { id: shown[0].0, key: "default".into() }).await;
        assert!(d.decided.lock().unwrap().is_empty());
        let (n, _, mut t) = setup(PcMode::Off, true);
        t.info("x".into(), "y".into()).await;
        assert!(n.shown.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn resolved_elsewhere_closes_note() {
        let (n, d, mut t) = setup(PcMode::Always, false);
        t.added(approval("a1", "tool")).await;
        let id = n.shown.lock().unwrap()[0].0;
        t.resolved("a1").await;
        assert_eq!(n.closed.lock().unwrap().clone(), [id]);
        // Нажатие на уже закрытое — без запроса к серверу.
        t.on_note(NoteEvent::Action { id, key: "deny".into() }).await;
        assert!(d.decided.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stale_click_shows_already_decided() {
        let (n, d, mut t) = setup(PcMode::Always, false);
        *d.reply.lock().unwrap() = Some(DecideReply { already: true, state: "allowed".into(), by: Some("phone".into()) });
        t.added(approval("a1", "tool")).await;
        let id = n.shown.lock().unwrap()[0].0;
        t.on_note(NoteEvent::Action { id, key: "deny".into() }).await;
        let shown = n.shown.lock().unwrap().clone();
        let (tid, last) = shown.last().unwrap();
        assert_eq!(last.summary, "Уже решено на телефоне");
        assert!(!last.sticky && last.actions.is_empty());
        // Нажатие на подсказку ничего не делает.
        t.on_note(NoteEvent::Action { id: *tid, key: "default".into() }).await;
        assert!(d.opened.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn question_only_opens() {
        let (n, d, mut t) = setup(PcMode::Always, false);
        t.added(approval("q1", "question")).await;
        let (id, note) = n.shown.lock().unwrap()[0].clone();
        assert_eq!(note.summary, "Gearsmiths: Claude спрашивает");
        // Сессия на другой модели: подпись от сервера.
        let mut g = approval("q2", "question");
        g.agent = "Gemini".into();
        assert_eq!(g.title(), "Gearsmiths: Gemini спрашивает");
        assert_eq!(note.actions.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["default", "open"]);
        t.on_note(NoteEvent::Action { id, key: "allow".into() }).await;
        assert!(d.decided.lock().unwrap().is_empty());
        assert_eq!(d.opened.lock().unwrap().clone(), ["#/p/gearsmiths?session=q1"]);
    }

    #[tokio::test]
    async fn modes() {
        let (n, _d, mut t) = setup(PcMode::Off, false);
        t.added(approval("a1", "tool")).await;
        assert!(n.shown.lock().unwrap().is_empty());
        let (n, _d, mut t) = setup(PcMode::WhenHidden, true);
        t.added(approval("a1", "tool")).await;
        assert!(n.shown.lock().unwrap().is_empty(), "окно в фокусе — без уведомления");
        let (n, _d, mut t) = setup(PcMode::WhenHidden, false);
        t.added(approval("a1", "tool")).await;
        assert_eq!(n.shown.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn summary_when_many_and_reconcile() {
        let (n, d, mut t) = setup(PcMode::Always, false);
        for i in 0..SUMMARY_FROM {
            t.added(approval(&format!("a{i}"), "tool")).await;
        }
        let shown = n.shown.lock().unwrap().clone();
        let (sid, s) = shown.last().unwrap().clone();
        assert_eq!(s.summary, format!("{SUMMARY_FROM} запросов ждут решения"));
        t.on_note(NoteEvent::Action { id: sid, key: "default".into() }).await;
        assert_eq!(d.opened.lock().unwrap().clone(), [""]);
        // Сервер после переподключения: остался один запрос — остальные и сводка закрываются.
        t.reconcile(vec![approval("a0", "tool")]).await;
        assert_eq!(t.shown_count(), 1);
        assert!(n.closed.lock().unwrap().contains(&sid));
    }
}

/// Настоящая сессионная шина D-Bus с поддельным сервером уведомлений и настоящий сервер панели.
/// Запуск: сервер панели с ждущим запросом на `SLVS_E2E_BASE`, затем
/// `SLVS_E2E_BASE=http://127.0.0.1:4399 dbus-run-session -- cargo test -p desk-app dbus_e2e -- --ignored`.
#[cfg(all(test, target_os = "linux"))]
mod dbus_e2e {
    use super::*;
    use std::sync::Mutex;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::OwnedValue;

    #[derive(Debug, Clone)]
    struct Call {
        id: u32,
        summary: String,
        actions: Vec<String>,
        urgency: Option<u8>,
        resident: Option<bool>,
        timeout: i32,
    }

    #[derive(Default, Clone)]
    struct Log {
        shown: Arc<Mutex<Vec<Call>>>,
        closed: Arc<Mutex<Vec<u32>>>,
    }

    struct FakeDaemon {
        log: Log,
        next: u32,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl FakeDaemon {
        #[allow(clippy::too_many_arguments)]
        async fn notify(
            &mut self,
            _app_name: String,
            replaces_id: u32,
            _app_icon: String,
            summary: String,
            _body: String,
            actions: Vec<String>,
            hints: HashMap<String, OwnedValue>,
            expire_timeout: i32,
        ) -> u32 {
            let id = if replaces_id != 0 {
                replaces_id
            } else {
                self.next += 1;
                self.next
            };
            let urgency = hints.get("urgency").and_then(|v| u8::try_from(v.clone()).ok());
            let resident = hints.get("resident").and_then(|v| bool::try_from(v.clone()).ok());
            self.log.shown.lock().unwrap().push(Call { id, summary, actions, urgency, resident, timeout: expire_timeout });
            id
        }

        async fn close_notification(&mut self, id: u32, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
            self.log.closed.lock().unwrap().push(id);
            let _ = Self::notification_closed(&emitter, id, 3).await;
        }

        fn get_capabilities(&self) -> Vec<String> {
            vec!["actions".into(), "body".into(), "body-markup".into()]
        }

        #[zbus(signal)]
        async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;
    }

    async fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..100 {
            if let Some(v) = f() {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("не дождались: {what}");
    }

    async fn pending(http: &reqwest::Client, base: &str) -> Vec<Value> {
        let v: Value = http.get(format!("{base}/api/approvals")).send().await.unwrap().json().await.unwrap();
        v["approvals"].as_array().cloned().unwrap_or_default()
    }

    #[tokio::test]
    #[ignore = "нужны сессионная шина D-Bus и сервер панели с ждущими запросами (SLVS_E2E_BASE)"]
    async fn dbus_e2e() {
        let base = std::env::var("SLVS_E2E_BASE").expect("SLVS_E2E_BASE");
        let log = Log::default();
        let path = "/org/freedesktop/Notifications";
        let daemon = zbus::connection::Builder::session()
            .unwrap()
            .name("org.freedesktop.Notifications")
            .unwrap()
            .serve_at(path, FakeDaemon { log: log.clone(), next: 100 })
            .unwrap()
            .build()
            .await
            .unwrap();
        let (notifier, notes) = dbus::DbusNotifier::connect("dialog-question".into()).await.unwrap();
        let http = reqwest::Client::new();
        let before = pending(&http, &base).await;
        assert!(before.len() >= 2, "нужно хотя бы два ждущих запроса-инструмента: {before:?}");
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let o = opened.clone();
        let desk: Arc<dyn Desk> = Arc::new(HttpDesk {
            base: base.clone(),
            http: http.clone(),
            open: Box::new(move |u| o.lock().unwrap().push(u.to_string())),
            active: Box::new(|| false),
        });
        tokio::spawn(run(base.clone(), http.clone(), Arc::new(notifier), notes, desk));

        // На каждый ждущий запрос — уведомление critical без срока, с кнопками.
        let shown = wait("уведомления", || {
            let s = log.shown.lock().unwrap().clone();
            (s.len() >= before.len()).then_some(s)
        })
        .await;
        let tools: Vec<&Call> = shown.iter().filter(|c| c.actions.contains(&"allow".to_string())).collect();
        assert!(tools.len() >= 2, "{shown:?}");
        for c in &tools {
            assert_eq!((c.urgency, c.resident, c.timeout), (Some(2), Some(false), 0), "{c:?}");
            assert_eq!(c.actions, ["default", "Открыть", "allow", "Разрешить", "deny", "Отклонить"]);
            assert!(c.summary.contains(": разрешить "), "{}", c.summary);
        }
        let emitter = daemon.object_server().interface::<_, FakeDaemon>(path).await.unwrap();

        // «Разрешить» в уведомлении → сервер: решено на ПК, уведомление закрыто.
        let first = tools[0].clone();
        FakeDaemon::action_invoked(emitter.signal_emitter(), first.id, "allow").await.unwrap();
        wait("закрытие после «Разрешить»", || log.closed.lock().unwrap().contains(&first.id).then_some(())).await;
        let left = pending(&http, &base).await;
        assert_eq!(left.len(), before.len() - 1);
        // Повторное нажатие на то же уведомление ничего не делает.
        FakeDaemon::action_invoked(emitter.signal_emitter(), first.id, "deny").await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(pending(&http, &base).await.len(), left.len());

        // Решение в другом месте (панель «Ждут решения») закрывает уведомление на ПК.
        let other = left.iter().find(|a| a["kind"] == "tool").unwrap()["id"].as_str().unwrap().to_string();
        let r: Value = http
            .post(format!("{base}/api/approvals/{other}/decide"))
            .json(&serde_json::json!({ "decision": "deny", "by": "ui" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(r["already"], false);
        wait("закрытие после решения в панели", || {
            let closed = log.closed.lock().unwrap();
            shown.iter().filter(|c| closed.contains(&c.id)).count().ge(&2).then_some(())
        })
        .await;
        // «Открыть» по щелчку.
        if let Some(q) = shown.iter().find(|c| !c.actions.contains(&"allow".to_string())) {
            FakeDaemon::action_invoked(emitter.signal_emitter(), q.id, "default").await.unwrap();
            wait("открыть сессию", || (!opened.lock().unwrap().is_empty()).then_some(())).await;
            assert!(opened.lock().unwrap()[0].contains("?session="));
        }
    }
}
