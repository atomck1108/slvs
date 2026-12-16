//! Запуск: локальный вход 127.0.0.1 (окно на ПК) и удалённый вход для телефона — порт
//! `startServer` из `app.ts`.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::Extension;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::app::{guard, router, Remote};
use crate::config::{load_config, Env, Paths, ProcessEnv};
use crate::desk::Desk;
use crate::obsidian::{watch_path, watch_vault};
use crate::types::{ChangeSource, DeskEvent};

type Stop = Box<dyn FnOnce() + Send>;

/// Работающий сервер панели.
pub struct RunningServer {
    pub port: u16,
    pub desk: Arc<Desk>,
    tasks: Vec<JoinHandle<()>>,
    stops: Vec<Stop>,
}

impl RunningServer {
    /// Останавливает всё: входы, наблюдение, сессии Claude.
    pub async fn close(mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
        for stop in self.stops.drain(..) {
            stop();
        }
        // Снимок для продолжения после запуска — первым, пока сессии живы (`resume.rs`).
        crate::resume::on_shutdown(&self.desk, "quit");
        self.desk.remote_listening.store(false, Ordering::SeqCst);
        // Записи кураторов — до закрытия сессий (лента нужна снимку).
        crate::board::memory::checkpoint_all(&self.desk, std::time::Duration::from_secs(8)).await;
        self.desk.claude().close_all().await;
        // Доски — на диск последними: закрытие сессий ещё пишет в них.
        let board = self.desk.board.clone();
        let flushed = tokio::task::spawn_blocking(move || board.flush(std::time::Duration::from_secs(10))).await.unwrap_or(false);
        if !flushed {
            tracing::error!("доски: не все изменения записаны на диск при остановке");
        }
    }
}

/// Подключает настоящие Claude-сессии (`desk-claude`) вместо заглушки. Вызывать внутри tokio.
pub fn attach_claude(desk: &Arc<Desk>) {
    let backend = crate::claude_backend::DeskClaudeBackend::with_retries(desk.paths.data_dir.clone(), desk.host(), desk.config().loop_guard, desk.config().failover.server_error_retries, context_limits(desk));
    backend.manager().set_send_during_turn(desk.config().send_during_turn);
    desk.set_claude(backend);
    // Linux, macOS: нет Claude Code — поставить в фоне; ход виден в плашке и Настройки → Программы.
    crate::tools_setup::auto_install_claude(desk);
}

/// Пределы запроса (`board.context.requestLimits`) и окна моделей (`models.fallback.contextWindows`).
fn context_limits(desk: &Arc<Desk>) -> desk_claude::oversize::ContextLimits {
    let c = &desk.config().board.context;
    desk_claude::oversize::ContextLimits {
        request_limits: c.request_limits.clone(),
        context_windows: desk.config().failover.context_windows.clone(),
        preflight_pct: c.preflight_pct,
        handoff_tokens: c.handoff_tokens,
    }
}

/// Конфиг и сервисы из окружения процесса.
pub fn desk_from_env() -> anyhow::Result<Arc<Desk>> {
    // Windows: программы, поставленные мастером, — в PATH процесса (до запуска сессий и проверок).
    crate::tools_setup::extend_process_path();
    // Конфиг — из окружения процесса, как раньше; сервисы — через `keys.env` и входную оболочку.
    let paths = Paths::detect(&ProcessEnv);
    let config = load_config(&paths, &ProcessEnv)?;
    let env: Arc<dyn Env + Send + Sync> = Arc::new(crate::env_resolve::ResolvedEnv::start(&paths.data_dir));
    Ok(Desk::new(paths, config, env))
}

fn serve(listener: TcpListener, desk: &Arc<Desk>, remote: bool) -> JoinHandle<()> {
    let app = router(desk.clone())
        .layer(axum::middleware::from_fn_with_state(desk.clone(), guard))
        .layer(Extension(Remote(remote)));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await {
            tracing::error!("сервер: {e}");
        }
    })
}

/// Поднимает API и фронт на 127.0.0.1 (`port` 0 — любой свободный) и удалённый вход.
/// Ошибка привязки локального порта (`AddrInUse`) возвращается как есть.
/// Разово: из «разрешать всегда» Bash уходят обрывки тел here-doc и скриптов прежних версий
/// (`desk_claude::rules::clean_bash_rules`). Итог (по проекту — было, стало) — в `permissions-cleaned.json`,
/// он же метка, что чистка была.
async fn clean_permission_junk(desk: Arc<Desk>) {
    let mark = desk.paths.data_dir.join("permissions-cleaned.json");
    if mark.exists() {
        return;
    }
    let d = desk.clone();
    let done = tokio::task::spawn_blocking(move || {
        // PATH входной оболочки агента: без него свои программы (`~/.bun/bin`…) сочлись бы мусором.
        desk_claude::shell_env::login().get(true);
        // Через менеджер сессий: он держит копию правил; без него — сам файл.
        d.claude().clean_chat_rules().unwrap_or_else(|| desk_claude::rules::PermissionRules::new(d.paths.data_dir.join("permissions.json")).clean_junk())
    })
    .await;
    let Ok(counts) = done else { return };
    tracing::info!("правила «разрешать всегда»: убраны не-команды — {counts:?}");
    let _ = std::fs::write(&mark, serde_json::to_string_pretty(&counts).unwrap_or_default());
}

pub async fn start_server(desk: Arc<Desk>, port: u16) -> std::io::Result<RunningServer> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    desk.board.set_port(port);
    let mut tasks = vec![serve(listener, &desk, false), tokio::spawn(crate::update::check_loop(desk.updater.clone()))];
    // Карточки «Ждут решения» в Telegram: без токена бота ждёт его (`telegram/`).
    tasks.push(crate::telegram::spawn(&desk));
    if !cfg!(test) {
        // Отчёт владельцу за сутки по графику (`board/digest.rs`).
        tasks.push(tokio::spawn(crate::board::digest::run_loop(desk.clone())));
        // Куратор перечитывает правила репозиториев, когда они меняются (`board/rules_review.rs`).
        tasks.push(tokio::spawn(crate::board::rules_review::run_loop(desk.clone())));
        // Пункты плана куратора, ждущие запуск CI: итог — заметкой куратору (`board/ci_watch.rs`).
        tasks.push(tokio::spawn(crate::board::ci_watch::run_loop(desk.clone())));
        // Будильники куратора (`wake_at`): срок, пришедший пока панель стояла, — сразу после старта.
        tasks.push(tokio::spawn(crate::board::wake_subs::run_loop(desk.clone())));
        tasks.push(tokio::spawn(clean_permission_junk(desk.clone())));
    }
    // Снимок прошлого запуска — до того, как снимок на ходу его перезапишет.
    let resume_snap = crate::resume::take(&desk.paths.data_dir);
    // Сессий задач после перезапуска нет — ходы прерваны; задачи agtx — один раз импорт.
    crate::board::engine::recover(&desk);
    // Вопросы «Нужны решения»: что ждёт владельца сейчас — карточкой заново, закрытое без ответа — нет.
    crate::board::decisions::restore_after_restart(&desk).await;
    // Ждавшие одобрения защищённых путей — карточка заново (`board/protected.rs`).
    crate::board::protected::reask_after_restart(&desk);
    // Секретные файлы, что ждали владельца, — карточкой заново (значений не хранили).
    crate::secret_files::restore(&desk);
    if !cfg!(test) {
        let d = desk.clone();
        tasks.push(tokio::spawn(async move {
            crate::board::migrate::import_all(d.clone()).await;
            // Старые задачи (баги реестра, заметки) у проектов со своей доской — на доску, один раз.
            crate::board::migrate::import_legacy_all(&d);
            // agtx при своей доске не работает: его задачи — свои (влитые — в Done).
            for pid in d.config().project_ids() {
                if crate::board::native(&d.config(), &pid) {
                    crate::board::migrate::adopt_agtx(&d, &pid).await;
                }
            }
            // Очередь фаз, отложенная до перезапуска.
            for pid in d.config().project_ids() {
                if crate::board::native(&d.config(), &pid) {
                    crate::board::engine::schedule(&d, &pid).await;
                }
            }
            // Работа, прерванная перезапуском, продолжается сама (`resume.rs`).
            let r = d.clone();
            tokio::spawn(async move {
                crate::resume::run(r, resume_snap).await;
            });
        }));
    }
    let mut stops: Vec<Stop> = Vec::new();

    let bus = desk.bus.clone();
    if let Some(stop) = watch_vault(std::path::Path::new(&desk.config().vault_path), move || {
        bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Vault, project: None })
    }) {
        stops.push(stop);
    }
    // GitHub проектов — в локальную копию: при старте и раз в 5 минут (`work_sync.rs`).
    if !cfg!(test) {
        tasks.push(crate::work_sync::spawn(&desk));
        // Прогресс задач своей доски по транскриптам агентов на диске.
        tasks.push(crate::work_sync::spawn_disk_progress(&desk));
    }
    // Снимок для продолжения после перезапуска — на ходу, на случай падения.
    if !cfg!(test) {
        tasks.push(crate::resume::spawn_persist(&desk));
    }
    // Лимит Claude: остановка на пороге и продолжение после сброса (`claude_stop/`).
    if !cfg!(test) {
        tasks.push(crate::claude_stop_desk::spawn(&desk));
        tasks.push(desk.failover.spawn(crate::failover_desk::DeskFailoverEnv::shared(&desk)));
        // Свежие модели Bothub в провайдера CLIProxy: при старте и раз в 6 часов.
        tasks.push(crate::cliproxy_admin::bothub_sync::spawn(&desk));
        // macOS: сторож CLIProxy — поднять упавший прокси при старте и раз в минуту (`watchdog.rs`).
        tasks.push(crate::cliproxy_admin::watchdog::spawn(&desk));
        // Место на диске: потолки кэша сборок и журналов, авточистка при нехватке (`disk.rs`).
        tasks.push(crate::disk::spawn(&desk));
    }
    // Реестры багов рабочих проектов без своей доски: изменения сразу уходят во фронт (у проектов
    // со своей доской баги перенесены на доску и в списке задач не показываются).
    for project in desk.config().projects.clone() {
        if let Some(file) = project.bugs_file.as_ref().filter(|_| !crate::board::native(&desk.config(), &project.id)) {
            let bus = desk.bus.clone();
            let pid = project.id.clone();
            let path = std::path::PathBuf::from(file);
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            if path.exists() {
                if let Some(stop) = watch_path(
                    &dir,
                    false,
                    std::time::Duration::from_millis(400),
                    move |rel| rel.file_name() == Some(name.as_os_str()),
                    move || bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Vault, project: Some(pid.clone()) }),
                ) {
                    stops.push(stop);
                }
            }
        }
    }

    let remote = &desk.config().remote;
    if remote.enabled {
        match TcpListener::bind((remote.host.as_str(), remote.port)).await {
            Ok(l) => {
                desk.remote_listening.store(true, Ordering::SeqCst);
                tracing::info!("Удалённый вход для телефона: {}:{}", remote.host, remote.port);
                tasks.push(serve(l, &desk, true));
            }
            // Порт занят (например, второй экземпляр панели) — работаем без удалённого входа.
            Err(e) => tracing::error!("Удалённый вход не запущен: {e}"),
        }
    }
    Ok(RunningServer { port, desk, tasks, stops })
}

/// Отвечает ли на порту панель (а не что-то другое).
pub async fn is_desk_running(port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/status");
    let Ok(res) = reqwest::Client::new().get(url).timeout(std::time::Duration::from_secs(2)).send().await else { return false };
    if !res.status().is_success() {
        return false;
    }
    res.json::<serde_json::Value>().await.map(|v| v.get("claude").is_some()).unwrap_or(false)
}
