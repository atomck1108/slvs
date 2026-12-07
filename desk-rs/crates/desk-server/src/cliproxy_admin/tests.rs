//! Вкладка CLIProxy на подделках: программа (скрипт), релизы GitHub (локальный axum), systemctl.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;

use super::core::{self, AdminState, CmdOut, Ctx, RealRunner, Runner, OUR_UNIT};
use super::{detect, install, service, set_key, yaml_edit};

/// systemctl понарошку: юнит «запускает» программу — порт открыт, если в файле программы есть GOOD.
struct FakeSystemd {
    calls: Mutex<Vec<String>>,
    listener: Mutex<Port>,
    port: u16,
    binary: PathBuf,
}

/// Порт поддельной программы. Упавшая программа порт не отпускает, а держит привязанным без
/// `listen`: подключение получает отказ, а соседний тест (или процесс) не может занять номер и
/// «оживить» упавшую программу открытым портом (`wait_ready` смотрит только на порт).
#[allow(dead_code)] // `Held` только держит номер
enum Port {
    Free,
    Open(std::net::TcpListener),
    Held(tokio::net::TcpSocket),
}

impl FakeSystemd {
    fn up(&self) {
        let good = std::fs::read_to_string(&self.binary).is_ok_and(|t| t.contains("GOOD"));
        if !good {
            self.down();
            return;
        }
        let mut l = self.listener.lock().unwrap();
        if matches!(*l, Port::Open(_)) {
            return; // перезапуск рабочей программы: порт и так открыт, не отпускаем его соседям
        }
        *l = Port::Free;
        // Номер из `free_port` свободен не навсегда: параллельный тест мог ненадолго получить его
        // от ядра (`AddrInUse`). Ждём, пока отпустит, а не роняем тест.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        *l = Port::Open(loop {
            match std::net::TcpListener::bind(("127.0.0.1", self.port)) {
                Ok(listener) => break listener,
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(e) => panic!("порт {} поддельной программы: {e}", self.port),
            }
        });
    }

    /// Программа остановлена или упала: порт закрыт, но номер остаётся за ней.
    fn down(&self) {
        let mut l = self.listener.lock().unwrap();
        if matches!(*l, Port::Held(_)) {
            return;
        }
        *l = Port::Free;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let held = tokio::net::TcpSocket::new_v4().and_then(|s| s.bind(([127, 0, 0, 1], self.port).into()).map(|()| s));
            match held {
                Ok(s) => {
                    *l = Port::Held(s);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(e) => panic!("порт {} поддельной программы: {e}", self.port),
            }
        }
    }
}

#[async_trait]
impl Runner for FakeSystemd {
    async fn run(&self, program: &str, args: &[String], timeout: Duration) -> anyhow::Result<CmdOut> {
        if program != "systemctl" {
            return RealRunner.run(program, args, timeout).await;
        }
        self.calls.lock().unwrap().push(args.join(" "));
        let ok = |s: &str| Ok(CmdOut { code: Some(0), stdout: s.into(), stderr: String::new() });
        match args.get(1).map(String::as_str) {
            Some("show") => ok(&format!("ActiveState={}\nUnitFileState=enabled\nMainPID=0\n", if matches!(*self.listener.lock().unwrap(), Port::Open(_)) { "active" } else { "failed" })),
            Some("restart" | "start") => {
                self.up();
                ok("")
            }
            Some("stop") => {
                self.down();
                ok("")
            }
            _ => ok(""),
        }
    }
}

fn script(path: &Path, version: &str, mark: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = format!(
        "#!/bin/sh\n# {mark}\necho 'CLIProxyAPI Version: {version}, Commit: x, BuiltAt: y'\necho 'Usage of cli-proxy-api:' >&2\necho '  -claude-login' >&2\necho '  -codex-device-login' >&2\necho '  -config string' >&2\nexit 2\n"
    );
    std::fs::write(path, body).unwrap();
    core::set_mode(path, 0o755).unwrap();
}

/// Свободный порт, не выданный другому тесту этого прогона: ядро повторно отдаёт только что
/// освобождённый номер, и «упавшая» программа видела открытый порт соседнего теста.
fn free_port() -> u16 {
    static TAKEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut taken = TAKEN.lock().unwrap();
        if !taken.contains(&port) {
            taken.push(port);
            return port;
        }
    }
}

fn ctx(home: &Path, runner: Arc<dyn Runner>) -> Ctx {
    std::fs::create_dir_all(home.join("proc")).unwrap();
    Ctx {
        home: home.to_path_buf(),
        data_dir: home.join(".config/slvs"),
        keys_file: home.join(".cli-proxy-api/keys.env"),
        path_dirs: vec![],
        proc_root: home.join("proc"),
        runner,
        http: reqwest::Client::new(),
        github_api: String::new(),
        download_prefix: String::new(),
        ready_timeout: Duration::from_millis(1200),
        env_keys: Default::default(),
        fallback_keys: Default::default(),
        process_keys: Default::default(),
        launchd: false,
    }
}

/// Поддельные релизы: `/repo/releases/latest`, `/dl/<файл>`.
async fn fake_github(files: Vec<(String, Vec<u8>)>, tag: &str) -> String {
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let assets: Vec<serde_json::Value> = files.iter().map(|(n, _)| serde_json::json!({ "name": n, "browser_download_url": format!("{base}/dl/{n}") })).collect();
    let rel = serde_json::json!({ "tag_name": tag, "html_url": "x", "assets": assets });
    let files = Arc::new(files);
    let app = axum::Router::new().route("/repo/releases/latest", get(move || async move { axum::Json(rel) })).route(
        "/dl/{name}",
        get(move |axum::extract::Path(name): axum::extract::Path<String>| {
            let files = files.clone();
            async move { files.iter().find(|(n, _)| *n == name).map(|(_, b)| b.clone()).unwrap_or_default() }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// Архив релиза с программой-скриптом.
fn archive(dir: &Path, version: &str, mark: &str) -> (String, Vec<u8>) {
    let src = dir.join(format!("src-{version}-{mark}"));
    script(&src.join("cli-proxy-api"), version, mark);
    std::fs::write(src.join("LICENSE"), "MIT License").unwrap();
    std::fs::write(src.join("config.example.yaml"), "port: 8317\n").unwrap();
    let name = format!("CLIProxyAPI_{version}_linux_{}.tar.gz", install::asset_arch().unwrap());
    let out = dir.join(&name);
    let st = desk_claude::command::std_command("tar").arg("-czf").arg(&out).arg("-C").arg(&src).args(["cli-proxy-api", "LICENSE", "config.example.yaml"]).status().unwrap();
    assert!(st.success());
    (name, std::fs::read(out).unwrap())
}

struct Setup {
    _tmp: tempfile::TempDir,
    ctx: Ctx,
    fake: Arc<FakeSystemd>,
    bin: PathBuf,
}

/// Установлен 1.0.0 (GOOD) нашим юнитом и работает.
fn installed() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let bin = home.join(".local/share/slvs/cliproxy/cli-proxy-api");
    script(&bin, "1.0.0", "GOOD old");
    let port = free_port();
    std::fs::create_dir_all(home.join(".cli-proxy-api")).unwrap();
    std::fs::write(home.join(".cli-proxy-api/config.yaml"), format!("port: {port}\napi-keys:\n  - \"old-client-key\"\n")).unwrap();
    std::fs::create_dir_all(home.join(".config/systemd/user")).unwrap();
    std::fs::write(home.join(".config/systemd/user").join(OUR_UNIT), service::unit_text(&bin, Some(&home.join(".cli-proxy-api/config.yaml")))).unwrap();
    let fake = Arc::new(FakeSystemd { calls: Mutex::new(vec![]), listener: Mutex::new(Port::Free), port, binary: bin.clone() });
    fake.up();
    let ctx = ctx(&home, fake.clone());
    Setup { _tmp: tmp, ctx, fake, bin }
}

#[tokio::test]
async fn detects_existing_install_process_and_unit() {
    let s = installed();
    // Процесс в поддельном /proc.
    let p = s.ctx.proc_root.join("4242");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("comm"), "cli-proxy-api\n").unwrap();
    std::fs::write(p.join("cmdline"), format!("{}\0--config\0{}/.cli-proxy-api/config.yaml\0", s.bin.display(), s.ctx.home.display())).unwrap();
    let d = detect::detect(&s.ctx).await;
    assert_eq!(d.binary.as_deref(), Some(s.bin.as_path()));
    assert_eq!(d.version.as_deref(), Some("1.0.0"));
    assert_eq!(d.login_flags, vec!["claude-login", "codex-device-login"]);
    assert_eq!(d.process.as_ref().unwrap().pid, 4242);
    assert!(d.config_exists && d.reachable && d.systemd);
    assert_eq!(d.port, s.fake.port);
    assert_eq!(d.config_layout, Some("legacy"));
    let u = d.managed_unit().unwrap();
    assert!(u.ours && u.active.as_deref() == Some("active"));
    // Ключей нет — «не задан», без ошибок.
    assert!(!d.client_key.in_file && !d.management_key.in_file);
}

#[tokio::test]
async fn nothing_installed_is_quiet() {
    let tmp = tempfile::tempdir().unwrap();
    let c = ctx(tmp.path(), Arc::new(RealRunner));
    let d = detect::detect(&c).await;
    assert!(d.binary.is_none() && d.process.is_none() && !d.config_exists);
    let checks = super::run_checks(&c, &d, &[]).await;
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].state, "off");
}

#[tokio::test]
async fn update_with_checksum_and_restart() {
    let mut s = installed();
    let (name, bytes) = archive(s.ctx.home.as_path(), "2.0.0", "GOOD new");
    let sums = format!("{}  {name}\n", install::sha256_hex(&bytes));
    let base = fake_github(vec![(name, bytes), ("checksums.txt".into(), sums.into_bytes())], "v2.0.0").await;
    s.ctx.github_api = format!("{base}/repo");
    s.ctx.download_prefix = format!("{base}/dl/");
    let d = detect::detect(&s.ctx).await;
    let latest = install::latest(&s.ctx, true).await.unwrap();
    assert_eq!(latest.version, "2.0.0");
    let r = install::install(&s.ctx, &d).await.unwrap();
    assert!(r.restarted && r.checksum.starts_with("SHA-256 сверена"), "{r:?}");
    assert!(std::fs::read_to_string(&s.bin).unwrap().contains("GOOD new"));
    assert!(s.bin.with_file_name("cli-proxy-api.bak").is_file());
    assert!(s.bin.with_file_name("LICENSE").is_file());
    assert!(s.fake.calls.lock().unwrap().iter().any(|c| c == &format!("--user restart {OUR_UNIT}")));
    assert_eq!(detect::detect(&s.ctx).await.version.as_deref(), Some("2.0.0"));
}

#[tokio::test]
async fn bad_checksum_changes_nothing() {
    let mut s = installed();
    let (name, bytes) = archive(s.ctx.home.as_path(), "2.0.0", "GOOD new");
    let sums = format!("{}  {name}\n", "0".repeat(64));
    let base = fake_github(vec![(name, bytes), ("checksums.txt".into(), sums.into_bytes())], "v2.0.0").await;
    s.ctx.github_api = format!("{base}/repo");
    s.ctx.download_prefix = format!("{base}/dl/");
    let d = detect::detect(&s.ctx).await;
    let e = install::install(&s.ctx, &d).await.unwrap_err();
    assert!(format!("{e:#}").contains("не сходится"), "{e:#}");
    assert!(std::fs::read_to_string(&s.bin).unwrap().contains("GOOD old"));
    // Адрес не из официальных релизов не скачивается.
    s.ctx.download_prefix = "https://github.com/router-for-me/CLIProxyAPI/releases/download/".into();
    let e = install::install(&s.ctx, &d).await.unwrap_err();
    assert!(format!("{e:#}").contains("не из официальных"), "{e:#}");
}

#[tokio::test]
async fn failed_start_rolls_back() {
    let mut s = installed();
    let (name, bytes) = archive(s.ctx.home.as_path(), "2.0.0", "BAD new");
    let base = fake_github(vec![(name, bytes)], "v2.0.0").await;
    s.ctx.github_api = format!("{base}/repo");
    s.ctx.download_prefix = format!("{base}/dl/");
    let d = detect::detect(&s.ctx).await;
    let e = format!("{:#}", install::install(&s.ctx, &d).await.unwrap_err());
    assert!(e.contains("Вернул прежнюю — она снова работает"), "{e}");
    assert!(std::fs::read_to_string(&s.bin).unwrap().contains("GOOD old"));
    assert!(detect::port_open("127.0.0.1", s.fake.port).await);
}

#[tokio::test]
async fn fresh_install_creates_config_and_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let mut c = ctx(tmp.path(), Arc::new(RealRunner));
    let (name, bytes) = archive(tmp.path(), "2.0.0", "GOOD");
    let base = fake_github(vec![(name, bytes)], "v2.0.0").await;
    c.github_api = format!("{base}/repo");
    c.download_prefix = format!("{base}/dl/");
    let d = detect::detect(&c).await;
    let r = install::install(&c, &d).await.unwrap();
    assert_eq!(r.path, c.install_dir().join("cli-proxy-api"));
    assert!(r.notes[0].contains("checksums.txt"));
    let cfg = r.created_config.unwrap();
    let keys = core::read_keys(&c);
    let root = yaml_edit::parse(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    assert_eq!(yaml_edit::client_keys(&root), vec![keys["CLIPROXY_CLIENT_KEY"].clone()]);
    assert!(!r.restarted);
    let d = detect::detect(&c).await;
    assert_eq!(d.client_key_in_config, Some(true));
    assert!(d.management_in_config);
}

#[tokio::test]
async fn unit_is_not_clobbered_and_can_be_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let bin = home.join(".local/bin/cli-proxy-api");
    script(&bin, "1.0.0", "GOOD");
    let fake = Arc::new(FakeSystemd { calls: Mutex::new(vec![]), listener: Mutex::new(Port::Free), port: free_port(), binary: bin.clone() });
    let c = ctx(home, fake.clone());
    let units = home.join(".config/systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    let own = "[Service]\nExecStart=/home/x/cli-proxy-api --config /home/x/c.yaml\n";
    std::fs::write(units.join("cliproxyapi.service"), own).unwrap();
    let d = detect::detect(&c).await;
    assert!(d.managed_unit().is_none());
    let e = service::enable(&c, &d).await.unwrap_err().to_string();
    assert!(e.contains("cliproxyapi.service"), "{e}");
    assert!(!units.join(OUR_UNIT).exists());
    assert_eq!(std::fs::read_to_string(units.join("cliproxyapi.service")).unwrap(), own);
    // Принять юнит владельца: файл тот же, управляет панель.
    service::adopt(&c, &d, "cliproxyapi.service").unwrap();
    let d = detect::detect(&c).await;
    assert_eq!(d.managed_unit().unwrap().name, "cliproxyapi.service");
    service::enable(&c, &d).await.unwrap();
    assert!(fake.calls.lock().unwrap().iter().any(|x| x == "--user enable cliproxyapi.service"));
    assert_eq!(std::fs::read_to_string(units.join("cliproxyapi.service")).unwrap(), own);

    // Чужой файл под нашим именем тоже не перезаписывается.
    let tmp2 = tempfile::tempdir().unwrap();
    let home2 = tmp2.path();
    script(&home2.join(".local/bin/cli-proxy-api"), "1.0.0", "GOOD");
    let u2 = home2.join(".config/systemd/user");
    std::fs::create_dir_all(&u2).unwrap();
    std::fs::write(u2.join(OUR_UNIT), "[Service]\nExecStart=/bin/true\n").unwrap();
    let c2 = ctx(home2, fake.clone());
    let mut d2 = detect::detect(&c2).await;
    d2.units.retain(|u| u.name != OUR_UNIT); // имя не похоже на прокси — проверка по файлу
    let e = service::enable(&c2, &d2).await.unwrap_err().to_string();
    assert!(e.contains("не перезаписываю"), "{e}");

    // Нет юнитов: создаётся свой, с меткой.
    let tmp3 = tempfile::tempdir().unwrap();
    script(&tmp3.path().join(".local/bin/cli-proxy-api"), "1.0.0", "GOOD");
    let c3 = ctx(tmp3.path(), fake.clone());
    let d3 = detect::detect(&c3).await;
    service::enable(&c3, &d3).await.unwrap();
    let text = std::fs::read_to_string(tmp3.path().join(".config/systemd/user").join(OUR_UNIT)).unwrap();
    assert!(text.starts_with(core::UNIT_MARK));
    assert_eq!(AdminState::load(&c3).unit.as_deref(), Some(OUR_UNIT));
}

#[tokio::test]
async fn keys_written_private_and_never_returned() {
    let s = installed();
    let c = &s.ctx;
    std::fs::write(&c.keys_file, "# мои ключи\nCLIPROXY_CLIENT_KEY=old-client-key\nOTHER=1\n").unwrap();
    let d = detect::detect(c).await;
    assert_eq!(d.client_key_in_config, Some(true));
    let msg = set_key(c, &d, "client", Some("new-client-key-123"), false).await.unwrap();
    assert!(!msg.contains("new-client-key-123"));
    let text = std::fs::read_to_string(&c.keys_file).unwrap();
    assert!(text.contains("# мои ключи") && text.contains("OTHER=1") && text.contains("CLIPROXY_CLIENT_KEY=new-client-key-123"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&c.keys_file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let cfg = std::fs::read_to_string(c.home.join(".cli-proxy-api/config.yaml")).unwrap();
    assert!(cfg.contains("new-client-key-123") && !cfg.contains("old-client-key"));
    let msg = set_key(c, &d, "management", None, true).await.unwrap();
    let mk = core::read_keys(c)["CLIPROXY_MANAGEMENT_KEY"].clone();
    assert!(mk.starts_with("mg-slvs-") && !msg.contains(&mk));
    let d = detect::detect(c).await;
    let json = serde_json::to_string(&d).unwrap();
    assert!(!json.contains("new-client-key-123") && !json.contains(&mk));
    assert!(d.client_key.in_file && d.management_key.in_file && d.management_in_config);
    // Журнал прячет ключи.
    let secrets = core::secrets(c, Some(&cfg));
    assert_eq!(core::redact("auth new-client-key-123 ok", &secrets), "auth ••• ok");
    assert!(set_key(c, &d, "client", Some("short"), false).await.is_err());
}

#[tokio::test]
async fn config_write_keeps_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("config.yaml");
    std::fs::write(&p, "port: 1\n# c\n").unwrap();
    for i in 0..7 {
        super::write_config(&p, &format!("port: {}\n# c\n", i + 2)).unwrap();
    }
    assert_eq!(super::backups(&p).len(), 5);
    assert!(super::write_config(&p, "port: [").is_err());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "port: 8\n# c\n");
}

// ---------- прокси учёток на поддельном управляющем API ----------

/// Поддельный `/v0/management`: учётка OAuth (файл), ключ claude-api-key и провайдер
/// openai-compatibility. `fields` — есть ли `PATCH /auth-files/fields` (у старых версий нет).
struct FakeMgmt {
    claude: serde_json::Value,
    compat: serde_json::Value,
    calls: Vec<(String, serde_json::Value)>,
}

async fn fake_mgmt(auth_file: PathBuf, fields: bool) -> (String, Arc<Mutex<FakeMgmt>>) {
    use axum::extract::State as S;
    use axum::routing::get;
    use serde_json::{json, Value};
    let st = Arc::new(Mutex::new(FakeMgmt {
        claude: json!([{ "api-key": "sk-ant-secret-0001", "base-url": "https://api.anthropic.com", "proxy-url": "" }]),
        compat: json!([{ "name": "bothub", "base-url": "https://bothub.example/v1", "api-key-entries": [{ "api-key": "sk-bh-secret-0002" }], "models": [] }]),
        calls: vec![],
    }));
    let path = auth_file.clone();
    let mut app = axum::Router::new()
        .route(
            "/v0/management/auth-files",
            get(move || {
                let path = path.clone();
                async move { axum::Json(json!({ "files": [{ "name": "claude-a.json", "provider": "claude", "email": "a@x", "status": "active", "path": path }] })) }
            }),
        )
        .route(
            "/v0/management/claude-api-key",
            get(|S(st): S<Arc<Mutex<FakeMgmt>>>| async move { axum::Json(json!({ "claude-api-key": st.lock().unwrap().claude.clone() })) }).patch(
                |S(st): S<Arc<Mutex<FakeMgmt>>>, axum::Json(b): axum::Json<Value>| async move {
                    let mut s = st.lock().unwrap();
                    let i = b["index"].as_u64().unwrap() as usize;
                    s.claude[i]["proxy-url"] = b["value"]["proxy-url"].clone();
                    s.calls.push(("claude-api-key".into(), b));
                    axum::Json(json!({ "status": "ok" }))
                },
            ),
        )
        .route(
            "/v0/management/openai-compatibility",
            get(|S(st): S<Arc<Mutex<FakeMgmt>>>| async move { axum::Json(json!({ "openai-compatibility": st.lock().unwrap().compat.clone() })) }).patch(
                |S(st): S<Arc<Mutex<FakeMgmt>>>, axum::Json(b): axum::Json<Value>| async move {
                    let mut s = st.lock().unwrap();
                    s.compat[0]["api-key-entries"] = b["value"]["api-key-entries"].clone();
                    s.calls.push(("openai-compatibility".into(), b));
                    axum::Json(json!({ "status": "ok" }))
                },
            ),
        );
    if fields {
        // Как CLIProxy: пишет поле в файл учётки (а watcher и память — его забота).
        app = app.route(
            "/v0/management/auth-files/fields",
            axum::routing::patch(move |S(st): S<Arc<Mutex<FakeMgmt>>>, axum::Json(b): axum::Json<Value>| {
                let file = auth_file.clone();
                async move {
                    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
                    v["proxy_url"] = b["proxy_url"].clone();
                    std::fs::write(&file, v.to_string()).unwrap();
                    st.lock().unwrap().calls.push(("auth-files/fields".into(), b));
                    axum::Json(json!({ "status": "ok" }))
                }
            }),
        );
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = app.with_state(st.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, st)
}

/// Журнал теста в буфер: проверить, что пароля прокси в нём нет.
#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn account_proxy_write_clear_and_mask() {
    use super::mgmt::{self, Api};
    use super::proxy;
    let logs = LogBuf::default();
    let w = logs.clone();
    let _log = tracing::subscriber::set_default(tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || w.clone()).with_ansi(false).finish());
    // Другие тесты могли закешировать «событие никому не нужно» для этого места журнала.
    tracing::callsite::rebuild_interest_cache();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("claude-a.json");
    std::fs::write(&file, r#"{"type":"claude","email":"a@x","access_token":"tok","proxy_url":"http://old:pw0@h0:3128"}"#).unwrap();
    let (base, st) = fake_mgmt(file.clone(), true).await;
    let c = ctx(tmp.path(), Arc::new(RealRunner));
    let api = Api { ctx: &c, base, client_key: None, management_key: Some("mg-test".into()) };

    // Список: OAuth с прокси из файла (маска), ключи API — без самих ключей.
    let list = mgmt::accounts(&api).await.unwrap();
    let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["claude-a.json", "key:claude:0", "key:openai:bothub:0"]);
    assert_eq!(list[0].proxy_url.as_deref(), Some("http://old:***@h0:3128"));
    assert_eq!(list[0].proxy_host.as_deref(), Some("h0:3128"));
    assert_eq!((list[1].kind, list[1].label.as_str()), ("key", "ключ …0001 · api.anthropic.com"));
    assert_eq!(list[1].proxy_url, None);
    let json = serde_json::to_string(&list).unwrap();
    for secret in ["pw0", "sk-ant-secret-0001", "sk-bh-secret-0002", tmp.path().to_str().unwrap()] {
        assert!(!json.contains(secret), "{secret} в ответе");
    }

    // OAuth: запись, повтор с маской (пароль сохраняется), direct, очистка.
    let saved = mgmt::set_account_proxy(&api, "claude-a.json", "socks5://u:pw-secret@h:1080").await.unwrap();
    assert_eq!(saved.as_deref(), Some("socks5://u:***@h:1080"));
    let read = |f: &Path| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(f).unwrap()).unwrap();
    assert_eq!(read(&file)["proxy_url"], "socks5://u:pw-secret@h:1080");
    mgmt::set_account_proxy(&api, "claude-a.json", "socks5://u:***@h:1080").await.unwrap();
    assert_eq!(read(&file)["proxy_url"], "socks5://u:pw-secret@h:1080");
    assert!(mgmt::set_account_proxy(&api, "claude-a.json", "socks5://u:***@other:1080").await.is_err());
    assert_eq!(mgmt::set_account_proxy(&api, "claude-a.json", " DIRECT ").await.unwrap().as_deref(), Some("direct"));
    assert_eq!(read(&file)["proxy_url"], "direct");
    assert_eq!(mgmt::set_account_proxy(&api, "claude-a.json", "").await.unwrap(), None);
    assert_eq!(st.lock().unwrap().calls.last().unwrap().1, serde_json::json!({ "name": "claude-a.json", "proxy_url": "" }), "очистка — пустой строкой, не null");
    assert_eq!(mgmt::accounts(&api).await.unwrap()[0].proxy_url, None);

    // Ключ claude-api-key: PATCH {index, value:{proxy-url}}.
    mgmt::set_account_proxy(&api, "key:claude:0", "http://u:pw-key@p:3128").await.unwrap();
    assert_eq!(st.lock().unwrap().claude[0]["proxy-url"], "http://u:pw-key@p:3128");
    let l = mgmt::accounts(&api).await.unwrap();
    assert_eq!((l[1].proxy_url.as_deref(), l[1].proxy_host.as_deref()), (Some("http://u:***@p:3128"), Some("p:3128")));
    mgmt::set_account_proxy(&api, "key:claude:0", "").await.unwrap();
    assert_eq!(st.lock().unwrap().claude[0]["proxy-url"], "");

    // openai-compatibility: прокси в api-key-entries, ключ и прочие поля целы.
    mgmt::set_account_proxy(&api, "key:openai:bothub:0", "direct").await.unwrap();
    assert_eq!(st.lock().unwrap().compat[0]["api-key-entries"], serde_json::json!([{ "api-key": "sk-bh-secret-0002", "proxy-url": "direct" }]));

    // Неверный формат и неизвестная учётка.
    for bad in ["ftp://h", "h:3128", "http://"] {
        assert_eq!(mgmt::set_account_proxy(&api, "key:claude:0", bad).await.unwrap_err().to_string(), proxy::FORMAT_ERROR);
    }
    assert!(mgmt::set_account_proxy(&api, "nope.json", "direct").await.is_err());
    assert!(mgmt::set_account_proxy(&api, "key:codex:0", "direct").await.is_err());

    // Журнал: пароли прокси не попали.
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("socks5://u:***@h:1080") && text.contains("http://u:***@p:3128"), "{text}");
    assert!(!text.contains("pw-secret") && !text.contains("pw-key"), "{text}");
    account_proxy_file_fallback_keeps_bak().await;
}

/// Часть `account_proxy_write_clear_and_mask`: тот же поток, иначе событие журнала из
/// `set_account_proxy` на соседнем потоке без подписчика сбивает кеш tracing.
async fn account_proxy_file_fallback_keeps_bak() {
    use super::mgmt::{self, Api};
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("claude-a.json");
    let orig = r#"{"type":"claude","email":"a@x","access_token":"tok"}"#;
    std::fs::write(&file, orig).unwrap();
    // Старый CLIProxy: PATCH /auth-files/fields отвечает 404 — правим файл сами.
    let (base, _st) = fake_mgmt(file.clone(), false).await;
    let c = ctx(tmp.path(), Arc::new(RealRunner));
    let api = Api { ctx: &c, base, client_key: None, management_key: Some("mg-test".into()) };
    mgmt::set_account_proxy(&api, "claude-a.json", "socks5h://h:1080").await.unwrap();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((v["proxy_url"].as_str(), v["access_token"].as_str()), (Some("socks5h://h:1080"), Some("tok")));
    assert_eq!(std::fs::read_to_string(tmp.path().join("claude-a.json.bak")).unwrap(), orig);
    mgmt::set_account_proxy(&api, "claude-a.json", "").await.unwrap();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(v.get("proxy_url").is_none());
    let names: Vec<String> = std::fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains("claude-a")).collect();
    assert_eq!(names.len(), 2, "только файл и .bak, без временных: {names:?}");
}

#[tokio::test]
async fn proxy_check_goes_through_proxy() {
    use super::proxy;
    // «Прокси»: отвечает на любой запрос — значит, запрос к несуществующему хосту прошёл через него.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().fallback(|| async { "proxied" });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let r = proxy::check(&format!("http://u:pw-check@{addr}"), "http://upstream.invalid/", Duration::from_secs(5)).await;
    assert!(r.ok, "{r:?}");
    assert_eq!(r.status, Some(200));
    assert_eq!(r.via, format!("http://u:***@{addr}"));
    // Закрытый порт: ошибка без пароля.
    let dead = free_port();
    let r = proxy::check(&format!("socks5://u:pw-check@127.0.0.1:{dead}"), "https://api.anthropic.com/", Duration::from_secs(5)).await;
    assert!(!r.ok && r.error.is_some(), "{r:?}");
    assert!(!serde_json::to_string(&r).unwrap().contains("pw-check"), "{r:?}");
    // Напрямую — к живому адресу.
    let r = proxy::check("direct", &format!("http://{addr}/"), Duration::from_secs(5)).await;
    assert!(r.ok && r.via == "direct", "{r:?}");
    // socks5h с логином и паролем: имя хоста резолвит прокси, ответ — его.
    let (socks, seen) = fake_socks5().await;
    let r = proxy::check(&format!("socks5h://u:pw-socks@{socks}"), "http://upstream.invalid/", Duration::from_secs(5)).await;
    assert!(r.ok && r.status == Some(204), "{r:?}");
    assert_eq!(seen.lock().unwrap().as_slice(), ["u:pw-socks upstream.invalid:80"]);
}

/// Крошечный SOCKS5 с логином и паролем (RFC 1928/1929): на любой CONNECT отвечает сам
/// `204 No Content`. Записывает «логин:пароль хост:порт».
async fn fake_socks5() -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut b = [0u8; 2];
                s.read_exact(&mut b).await?;
                let mut methods = vec![0u8; b[1] as usize];
                s.read_exact(&mut methods).await?;
                s.write_all(&[5, 2]).await?; // только логин и пароль
                let mut v = [0u8; 2];
                s.read_exact(&mut v).await?;
                let mut user = vec![0u8; v[1] as usize];
                s.read_exact(&mut user).await?;
                let mut pl = [0u8; 1];
                s.read_exact(&mut pl).await?;
                let mut pass = vec![0u8; pl[0] as usize];
                s.read_exact(&mut pass).await?;
                s.write_all(&[1, 0]).await?;
                let mut h = [0u8; 4];
                s.read_exact(&mut h).await?;
                let host = match h[3] {
                    3 => {
                        let mut l = [0u8; 1];
                        s.read_exact(&mut l).await?;
                        let mut name = vec![0u8; l[0] as usize];
                        s.read_exact(&mut name).await?;
                        String::from_utf8_lossy(&name).to_string()
                    }
                    _ => {
                        let mut ip = [0u8; 4];
                        s.read_exact(&mut ip).await?;
                        std::net::Ipv4Addr::from(ip).to_string()
                    }
                };
                let mut port = [0u8; 2];
                s.read_exact(&mut port).await?;
                log.lock().unwrap().push(format!("{}:{} {host}:{}", String::from_utf8_lossy(&user), String::from_utf8_lossy(&pass), u16::from_be_bytes(port)));
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                let mut req = [0u8; 1024];
                let _ = s.read(&mut req).await?;
                s.write_all(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\n\r\n").await?;
                anyhow::Ok(())
            });
        }
    });
    (addr, seen)
}

/// Как на Windows: systemd нет — панель запускает CLIProxy сама (свой процесс, журнал в
/// `DATA_DIR/logs/cliproxy.log`, путь конфига с пробелом и кириллицей), ждёт порт и запоминает PID;
/// «Остановить» гасит этот процесс.
#[cfg(unix)]
#[tokio::test]
async fn start_without_systemd_supervises_process() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Мой профиль");
    let c = ctx(&home, Arc::new(RealRunner));
    // Порт открывает сам тест, когда подделка запустилась: подделка — только sh и sleep. python3
    // в проверках панели падает: панель из AppImage передаёт им свои PYTHONHOME/PYTHONPATH.
    // Номер с выбора до конца теста привязан к нам — соседние тесты его не займут.
    let hold = tokio::net::TcpSocket::new_v4().unwrap();
    hold.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = hold.local_addr().unwrap().port();
    let bin = home.join("AppData/Local/slvs/cliproxy/cli-proxy-api");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, "#!/bin/sh\nd=$(dirname \"$0\")\nprintf '%s\\n' \"$@\" > \"$d/args.tmp\"\nmv \"$d/args.tmp\" \"$d/args.txt\"\nexec sleep 60\n").unwrap();
    core::set_mode(&bin, 0o755).unwrap();
    let args_file = bin.with_file_name("args.txt");
    let opener = {
        let args_file = args_file.clone();
        tokio::spawn(async move {
            for _ in 0..600 {
                if args_file.is_file() {
                    return Some(hold.listen(16).unwrap());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            None
        })
    };
    let cfg = home.join(".cli-proxy-api/config.yaml");
    std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    std::fs::write(&cfg, format!("port: {port}\r\n")).unwrap();
    let mut c = c;
    c.ready_timeout = Duration::from_secs(30);
    // Жив ли процесс, «Остановить» смотрит в настоящем /proc (на Windows — tasklist).
    c.proc_root = PathBuf::from("/proc");
    let d = detect::Detected { binary: Some(bin.clone()), config: Some(cfg.clone()), config_exists: true, host: "127.0.0.1".into(), port, systemd: false, ..Default::default() };
    let started = service::start(&c, &d).await;
    let log = std::fs::read_to_string(c.supervised_log()).unwrap_or_default();
    assert_eq!(started.as_deref().map_err(|e| e.to_string()), Ok("Запущен"), "журнал: {log}");
    let _listener = opener.await.unwrap().expect("подделка запущена");
    let pid = AdminState::load(&c).supervised_pid.expect("PID запомнен");
    assert!(detect::pid_alive(&c, pid));
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert_eq!(args.lines().collect::<Vec<_>>(), ["--config", cfg.to_str().unwrap()], "путь с пробелом — одним аргументом");
    assert!(c.supervised_log().is_file());
    let mut running = d.clone();
    running.reachable = true;
    running.process = Some(detect::ProcInfo { pid, exe: Some(bin), config: Some(cfg), supervised: true });
    service::stop(&c, &running).await.unwrap();
    assert!(AdminState::load(&c).supervised_pid.is_none());
    for _ in 0..100 {
        if !detect::pid_alive(&c, pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("процесс не остановлен");
}

/// `keys.env`, сохранённый Блокнотом: BOM и CRLF. Ключи читаются, замена не плодит дублей.
#[test]
fn keys_env_from_notepad() {
    let tmp = tempfile::tempdir().unwrap();
    let c = ctx(tmp.path(), Arc::new(RealRunner));
    std::fs::create_dir_all(c.keys_file.parent().unwrap()).unwrap();
    std::fs::write(&c.keys_file, "\u{feff}CLIPROXY_MANAGEMENT_KEY=mg-1\r\nCLIPROXY_CLIENT_KEY=\"sk-1\"\r\n").unwrap();
    let keys = core::read_keys(&c);
    assert_eq!((keys["CLIPROXY_MANAGEMENT_KEY"].as_str(), keys["CLIPROXY_CLIENT_KEY"].as_str()), ("mg-1", "sk-1"));
    core::write_key(&c, "CLIPROXY_MANAGEMENT_KEY", "mg-2").unwrap();
    let text = std::fs::read_to_string(&c.keys_file).unwrap();
    assert_eq!(text.matches("CLIPROXY_MANAGEMENT_KEY=").count(), 1, "{text:?}");
    assert_eq!(core::read_keys(&c)["CLIPROXY_MANAGEMENT_KEY"], "mg-2");
    assert_eq!(super::mgmt::Api::new(&c, "http://x").management_key.as_deref(), Some("mg-2"));
}

/// CLIProxy слушает порт из `config.yaml`, а остальная панель ходит на 8317: адрес записывается в
/// `keys.env` (`CLIPROXY_BASE_URL`), и список моделей идёт туда же. Совпадает — ничего не пишется.
#[tokio::test]
async fn panel_base_url_follows_config_port() {
    let s = installed();
    let c = &s.ctx;
    let d = detect::detect(c).await;
    assert!(d.reachable && d.port == s.fake.port);
    assert_eq!(core::panel_base_url(c), "http://127.0.0.1:8317");
    assert_eq!(core::align_base_url(c, &d).unwrap().as_deref(), Some("http://127.0.0.1:8317"));
    let want = format!("http://127.0.0.1:{}", s.fake.port);
    assert_eq!(core::read_keys(c)["CLIPROXY_BASE_URL"], want);
    assert_eq!(core::panel_base_url(c), want);
    assert_eq!(core::align_base_url(c, &detect::detect(c).await).unwrap(), None, "второй раз — без изменений");
    let mut stopped = d.clone();
    stopped.reachable = false;
    stopped.base_url = "http://127.0.0.1:1".into();
    assert_eq!(core::align_base_url(c, &stopped).unwrap(), None, "не отвечает — адрес не трогаем");
}

/// launchctl понарошку (macOS): `bootstrap` «запускает» программу (порт открыт), `bootout` —
/// гасит, `print` отвечает, загружено ли задание. systemd нет.
struct FakeLaunchd {
    sys: FakeSystemd,
    loaded: Mutex<bool>,
}

#[async_trait]
impl Runner for FakeLaunchd {
    async fn run(&self, program: &str, args: &[String], timeout: Duration) -> anyhow::Result<CmdOut> {
        let out = |code: i32, s: &str| Ok(CmdOut { code: Some(code), stdout: s.into(), stderr: String::new() });
        match program {
            "systemctl" => out(1, ""),
            "id" => out(0, "501\n"),
            "launchctl" => {
                self.sys.calls.lock().unwrap().push(args.join(" "));
                let mut loaded = self.loaded.lock().unwrap();
                match args[0].as_str() {
                    "print" if *loaded => out(0, "gui/501/local.slvs.cliproxy = {\n\tstate = running\n\tpid = 4242\n}\n"),
                    "print" => out(113, "Could not find service"),
                    "bootstrap" => {
                        *loaded = true;
                        self.sys.up();
                        out(0, "")
                    }
                    "bootout" => {
                        *loaded = false;
                        self.sys.down();
                        out(0, "")
                    }
                    _ => out(0, ""),
                }
            }
            _ => RealRunner.run(program, args, timeout).await,
        }
    }
}

/// macOS: «Запустить» создаёт LaunchAgent (KeepAlive) и загружает его в launchd — прокси живёт
/// отдельно от приложения; «Остановить» выгружает задание; автозапуск — plist в LaunchAgents.
#[tokio::test]
async fn launchd_agent_start_stop_and_autostart() {
    let s = installed();
    std::fs::remove_dir_all(s.ctx.home.join(".config/systemd")).unwrap();
    // Порт переходит к подделке launchctl, прокси пока не запущен.
    let port = std::mem::replace(&mut *s.fake.listener.lock().unwrap(), Port::Free);
    let fake = Arc::new(FakeLaunchd { sys: FakeSystemd { calls: Mutex::new(vec![]), listener: Mutex::new(port), port: s.fake.port, binary: s.bin.clone() }, loaded: Mutex::new(false) });
    fake.sys.down();
    let mut c = ctx(&s.ctx.home, fake.clone());
    c.launchd = true;
    let d = detect::detect(&c).await;
    assert!(d.launchd && !d.systemd && !d.reachable && d.managed_unit().is_none());
    assert_eq!(service::start(&c, &d).await.unwrap(), "Запущен");
    let plist = c.launch_agents_dir().join("local.slvs.cliproxy.plist");
    let text = std::fs::read_to_string(&plist).unwrap();
    let cfg = s.ctx.home.join(".cli-proxy-api/config.yaml");
    assert_eq!(super::launchd::plist_args(&text), [s.bin.to_str().unwrap(), "--config", cfg.to_str().unwrap()]);
    assert!(text.contains("<key>KeepAlive</key>"));
    let calls = fake.sys.calls.lock().unwrap().clone();
    assert!(calls.contains(&format!("bootstrap gui/501 {}", plist.display())), "{calls:?}");
    assert!(!calls.iter().any(|c| c.starts_with("bootout")), "незагруженное задание не выгружаем: {calls:?}");

    let d = detect::detect(&c).await;
    let u = d.managed_unit().unwrap();
    assert_eq!((u.name.as_str(), u.active.as_deref(), u.enabled.as_deref(), u.main_pid), ("local.slvs.cliproxy", Some("active"), Some("enabled"), Some(4242)));
    assert!(d.running() && d.reachable);

    // Автозапуск выкл: plist уходит из LaunchAgents, задание не трогается.
    service::disable(&c, &d).await.unwrap();
    assert!(!plist.exists() && c.launch_agent_path(false).is_file());
    assert!(AdminState::load(&c).autostart_off);
    assert_eq!(detect::detect(&c).await.managed_unit().unwrap().enabled.as_deref(), Some("disabled"));
    // Перезапуск при выключенном автозапуске: plist остаётся вне LaunchAgents.
    fake.sys.calls.lock().unwrap().clear();
    let d = detect::detect(&c).await;
    assert_eq!(service::restart(&c, &d).await.unwrap(), "Перезапущен");
    let calls = fake.sys.calls.lock().unwrap().clone();
    assert!(calls.contains(&"bootout gui/501/local.slvs.cliproxy".to_string()) && calls.iter().any(|c| c.starts_with("bootstrap")), "{calls:?}");
    assert!(!plist.exists() && c.launch_agent_path(false).is_file());
    service::enable(&c, &d).await.unwrap();
    assert!(plist.is_file() && !c.launch_agent_path(false).exists());

    let d = detect::detect(&c).await;
    service::stop(&c, &d).await.unwrap();
    assert!(!*fake.loaded.lock().unwrap(), "задание выгружено: KeepAlive не поднимет прокси снова");
    assert!(!detect::port_open("127.0.0.1", fake.sys.port).await);
}

/// Сторож (macOS): прокси лежит — поднимает через LaunchAgent; остановлен кнопкой — не трогает;
/// работает — ничего не делает.
#[tokio::test]
async fn watchdog_raises_fallen_proxy_but_not_stopped_one() {
    let s = installed();
    std::fs::remove_dir_all(s.ctx.home.join(".config/systemd")).unwrap();
    let port = std::mem::replace(&mut *s.fake.listener.lock().unwrap(), Port::Free);
    let fake = Arc::new(FakeLaunchd { sys: FakeSystemd { calls: Mutex::new(vec![]), listener: Mutex::new(port), port: s.fake.port, binary: s.bin.clone() }, loaded: Mutex::new(false) });
    fake.sys.down();
    let mut c = ctx(&s.ctx.home, fake.clone());
    c.launchd = true;

    // Остановлен вручную: не поднимаем.
    AdminState { stopped_by_user: true, ..Default::default() }.save(&c).unwrap();
    assert!(!super::watchdog::check(&c).await.unwrap());
    assert!(!fake.sys.calls.lock().unwrap().iter().any(|c| c.starts_with("bootstrap")));

    // Упал (или Mac перезагружен с выключенным автозапуском): поднимаем.
    AdminState::default().save(&c).unwrap();
    assert!(super::watchdog::check(&c).await.unwrap());
    assert!(detect::port_open("127.0.0.1", fake.sys.port).await);
    assert!(fake.sys.calls.lock().unwrap().iter().any(|c| c.starts_with("bootstrap gui/501 ")));

    // Жив — ничего не делает.
    fake.sys.calls.lock().unwrap().clear();
    assert!(!super::watchdog::check(&c).await.unwrap());
    assert!(!fake.sys.calls.lock().unwrap().iter().any(|c| c.starts_with("bootstrap") || c.starts_with("bootout")));
}
