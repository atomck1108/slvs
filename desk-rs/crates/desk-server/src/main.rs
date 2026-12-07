//! `desk-server`: сервер панели без окна (без окна Tauri).

fn main() -> anyhow::Result<()> {
    // `--setup`, `--cliproxy-autostart`: мастер установки без окна (`tools_setup.rs`).
    if let Some(code) = desk_server::tools_setup::cli(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    desk_server::mem::tune_allocator();
    tokio::runtime::Builder::new_multi_thread().worker_threads(worker_threads()).enable_all().build()?.block_on(run())
}

/// Панели хватает нескольких нитей: на многоядерной машине по нити (и стеку, и арене) на ядро — лишнее.
fn worker_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4))
}

async fn run() -> anyhow::Result<()> {
    // Консоль и DATA_DIR/logs/desk-<дата>.log.
    desk_server::daylog::init_tracing(&desk_server::config::data_dir(&desk_server::config::ProcessEnv));
    let desk = desk_server::desk_from_env()?;
    // DESK_CLAUDE=stub — без Claude-сессий (заглушка отвечает 501).
    if std::env::var("DESK_CLAUDE").as_deref() != Ok("stub") {
        desk_server::attach_claude(&desk);
    }
    let port = desk.config().port;
    let dist = desk.paths.web_dist.clone();
    let server = desk_server::start_server(desk, port).await?;
    let web = if dist.exists() || cfg!(feature = "embed-web") {
        format!("http://localhost:{}", server.port)
    } else {
        "http://localhost:5173 (vite dev)".into()
    };
    println!("S.L.V.S. API: http://127.0.0.1:{}  ·  панель: {web}", server.port);
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    server.close().await;
    Ok(())
}
