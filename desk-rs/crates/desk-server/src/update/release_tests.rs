//! Готовые сборки: версии, вид установки, файл релиза, sha256, GitHub API (заглушка на 127.0.0.1).

use super::*;
use std::sync::atomic::AtomicUsize;

use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;

fn probe(os: &str, arch: &str, exe: &str) -> Probe {
    Probe { os: os.into(), arch: arch.into(), exe: PathBuf::from(exe), ..Default::default() }
}

#[test]
fn versions_compare_by_numbers_labels_and_describe_tail() {
    assert!(is_newer("0.1.12", "0.1.11"));
    assert!(is_newer("v0.1.10", "0.1.9"), "числа, а не строки");
    assert!(is_newer("0.2.0", "0.1.99"));
    assert!(!is_newer("0.1.11", "0.1.11"));
    assert!(!is_newer("0.1.10", "0.1.11"));
    // Сборка после тега (`git describe`) — не старше своего релиза, но старше следующего.
    assert!(!is_newer("0.1.11", "0.1.11-3-gabc1234"));
    assert!(is_newer("0.1.12", "0.1.11-3-gabc1234"));
    // Предварительная версия младше той же без метки.
    assert!(is_newer("0.1.12", "0.1.12-rc1"));
    assert!(!is_newer("0.1.12-rc1", "0.1.12"));
    // Непонятный релиз не предлагается; непонятная установленная — старше любого релиза.
    assert!(!is_newer("nightly", "0.1.11"));
    assert!(is_newer("0.1.0", "dev"));
    assert_eq!(parse_version("0.1.11-3-gabc1234").map(|v| (v.core, v.post, v.pre)), Some(((0, 1, 11), 3, None)));
    assert_eq!(parse_version("1.2"), None);
    assert_eq!(parse_version("1.2.3.4"), None);
}

#[test]
fn install_kind_from_paths() {
    let k = |p: &Probe| detect_kind(p);
    // install.json важнее всего: обновление из клона как раньше.
    assert_eq!(k(&Probe { source: true, ..probe("windows", "x86_64", r"C:\Users\u\AppData\Local\S.L.V.S\slvs.exe") }), InstallKind::Source);
    // Разработка и стенды: бинарник из target — релизы не проверяются.
    assert_eq!(k(&probe("linux", "x86_64", "/home/u/repo/desk-rs/target/debug/slvs")), InstallKind::Dev);
    assert_eq!(k(&probe("windows", "x86_64", r"C:\w\desk-rs\target\x86_64-pc-windows-msvc\release\slvs.exe")), InstallKind::Dev);
    assert_eq!(k(&probe("windows", "x86_64", r"C:\Users\u\AppData\Local\S.L.V.S\slvs.exe")), InstallKind::Nsis);
    assert_eq!(k(&Probe { scoop: true, ..probe("windows", "x86_64", r"C:\Users\u\AppData\Local\S.L.V.S\slvs.exe") }), InstallKind::Scoop);
    let app = "/Applications/S.L.V.S..app/Contents/MacOS/slvs";
    assert_eq!(k(&probe("macos", "aarch64", app)), InstallKind::Dmg);
    assert_eq!(k(&Probe { brew: true, ..probe("macos", "aarch64", app) }), InstallKind::Brew);
    assert_eq!(app_bundle(Path::new(app)), Some(PathBuf::from("/Applications/S.L.V.S..app")));
    assert_eq!(dmg_blocked(Path::new(app), Lang::Ru), None);
    assert!(dmg_blocked(Path::new("/Volumes/S.L.V.S./S.L.V.S..app/Contents/MacOS/slvs"), Lang::Ru).is_some());
    assert!(dmg_blocked(Path::new("/private/var/folders/x/AppTranslocation/1/d/S.L.V.S..app/Contents/MacOS/slvs"), Lang::Ru).is_some());
    assert_eq!(k(&probe("linux", "x86_64", "/usr/bin/slvs")), InstallKind::Arch);
    // AppImage без install.json и прочее — обновления из программы нет.
    assert_eq!(k(&probe("linux", "x86_64", "/home/u/Applications/SLVS.AppImage")), InstallKind::Unknown);
    assert!(!InstallKind::Unknown.checks_releases() && !InstallKind::Dev.checks_releases() && !InstallKind::Source.checks_releases());
    assert!(InstallKind::Nsis.self_installs() && InstallKind::Dmg.self_installs());
    assert!(!InstallKind::Scoop.self_installs() && !InstallKind::Brew.self_installs() && !InstallKind::Arch.self_installs());
}

fn asset(name: &str, size: u64) -> Asset {
    Asset { name: name.into(), size, browser_download_url: format!("https://example.invalid/{name}"), digest: None }
}

fn release(v: &str) -> Release {
    Release {
        tag_name: format!("v{v}"),
        body: Some("  Что нового\n".into()),
        html_url: format!("https://github.com/o/r/releases/tag/v{v}"),
        assets: vec![
            asset(&format!("slvs-{v}-arm64.dmg"), 10),
            asset(&format!("slvs-{v}-arm64.dmg.sha256"), 1),
            asset(&format!("slvs-{v}-x64-setup.exe"), 20),
            asset(&format!("slvs-{v}-x86_64.pkg.tar.zst"), 30),
            asset(&format!("slvs-{v}-x86_64.pkg.tar.zst.sha256"), 1),
        ],
        ..Default::default()
    }
}

#[test]
fn asset_per_platform_and_commands() {
    let r = release("0.1.12");
    let name = |k, arch| pick_asset(&r, k, arch).map(|a| a.name.as_str());
    assert_eq!(name(InstallKind::Nsis, "x86_64"), Some("slvs-0.1.12-x64-setup.exe"));
    assert_eq!(name(InstallKind::Scoop, "x86_64"), Some("slvs-0.1.12-x64-setup.exe"));
    assert_eq!(name(InstallKind::Dmg, "aarch64"), Some("slvs-0.1.12-arm64.dmg"), "не .dmg.sha256");
    assert_eq!(name(InstallKind::Arch, "x86_64"), Some("slvs-0.1.12-x86_64.pkg.tar.zst"));
    // Под Intel-Mac и Windows на ARM сборок не выпускается.
    assert_eq!(name(InstallKind::Dmg, "x86_64"), None);
    assert_eq!(name(InstallKind::Nsis, "aarch64"), None);
    assert_eq!(name(InstallKind::Source, "x86_64"), None);
    let dmg = pick_asset(&r, InstallKind::Dmg, "aarch64").unwrap();
    assert_eq!(checksum_asset(&r, dmg).map(|a| a.name.as_str()), Some("slvs-0.1.12-arm64.dmg.sha256"));
    let exe = pick_asset(&r, InstallKind::Nsis, "x86_64").unwrap();
    assert_eq!(checksum_asset(&r, exe), None);
    assert_eq!(manual_command(InstallKind::Scoop, None, Lang::Ru).as_deref(), Some("scoop update slvs"));
    assert_eq!(manual_command(InstallKind::Brew, None, Lang::Ru).as_deref(), Some("brew upgrade --cask slvs"));
    let pkg = pick_asset(&r, InstallKind::Arch, "x86_64");
    assert_eq!(
        manual_command(InstallKind::Arch, pkg, Lang::Ru).as_deref(),
        Some("curl -fLO https://example.invalid/slvs-0.1.12-x86_64.pkg.tar.zst && sudo pacman -U ./slvs-0.1.12-x86_64.pkg.tar.zst")
    );
    assert_eq!(manual_command(InstallKind::Nsis, None, Lang::Ru), None);
    assert_eq!(manual_command(InstallKind::Dmg, None, Lang::Ru), None);
    assert_eq!(r.notes(), "Что нового");
}

#[test]
fn checksum_parsing_and_file_check() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("slvs.exe");
    std::fs::write(&f, b"hello").unwrap();
    let sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    assert_eq!(sha256_file(&f).unwrap(), sha);
    assert_eq!(parse_sha256(&format!("{}  slvs.exe\n", sha.to_uppercase())).as_deref(), Some(sha));
    assert_eq!(parse_sha256(&format!("\u{feff}{sha} *slvs.exe")).as_deref(), Some(sha));
    assert_eq!(parse_sha256("abc  slvs.exe"), None);
    assert_eq!(digest_sha256(&Asset { digest: Some(format!("sha256:{sha}")), ..Default::default() }).as_deref(), Some(sha));
    assert_eq!(digest_sha256(&Asset { digest: Some("md5:abc".into()), ..Default::default() }), None);
    assert!(verify_file(&f, 5, Some(sha), Lang::Ru).is_ok());
    assert!(verify_file(&f, 5, None, Lang::Ru).is_ok(), "без опубликованного sha256 — только размер");
    let e = verify_file(&f, 6, Some(sha), Lang::Ru).unwrap_err();
    assert!(e.contains("Размер"), "{e}");
    let e = verify_file(&f, 5, Some(&"0".repeat(64)), Lang::Ru).unwrap_err();
    assert!(e.contains("sha256"), "{e}");
}

// ---------- GitHub API: заглушка ----------

const ASSET_BODY: &[u8] = b"installer bytes";

struct Mock {
    base: String,
    hits: Arc<AtomicUsize>,
    /// Ответ «лимит исчерпан» вместо релиза.
    limited: Arc<AtomicBool>,
}

async fn mock_github(repo: &str, version: &'static str, sha_file: Option<String>) -> Mock {
    let hits = Arc::new(AtomicUsize::new(0));
    let limited = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (h, l, b) = (hits.clone(), limited.clone(), base.clone());
    let latest = move |headers: HeaderMap| {
        let (h, l, b) = (h.clone(), l.clone(), b.clone());
        async move {
            h.fetch_add(1, Ordering::SeqCst);
            if l.load(Ordering::SeqCst) {
                let reset = (now_secs() + 600).to_string();
                return (StatusCode::FORBIDDEN, [("x-ratelimit-remaining", "0".to_string()), ("x-ratelimit-reset", reset)], String::new()).into_response();
            }
            let etag = format!("\"{version}\"");
            if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
                return StatusCode::NOT_MODIFIED.into_response();
            }
            let setup = format!("slvs-{version}-x64-setup.exe");
            let body = serde_json::json!({
                "tag_name": format!("v{version}"),
                "body": "Исправления",
                "html_url": format!("{b}/o/r/releases/tag/v{version}"),
                "draft": false,
                "prerelease": false,
                "assets": [
                    { "name": setup, "size": ASSET_BODY.len(), "browser_download_url": format!("{b}/dl/{setup}") },
                    { "name": format!("{setup}.sha256"), "size": 90, "browser_download_url": format!("{b}/dl/{setup}.sha256") },
                    { "name": format!("slvs-{version}-arm64.dmg"), "size": 3, "browser_download_url": format!("{b}/dl/x.dmg"), "digest": "sha256:00" }
                ]
            });
            ([("etag", etag)], axum::Json(body)).into_response()
        }
    };
    let sum = move || {
        let s = sha_file.clone();
        async move { s.unwrap_or_default() }
    };
    let app = axum::Router::new()
        .route(&format!("/repos/{repo}/releases/latest"), get(latest))
        .route(&format!("/dl/slvs-{version}-x64-setup.exe"), get(|| async { ASSET_BODY }))
        .route(&format!("/dl/slvs-{version}-x64-setup.exe.sha256"), get(sum));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Mock { base, hits, limited }
}

#[tokio::test]
async fn github_latest_uses_etag_and_respects_rate_limit() {
    let m = mock_github("o/r", "0.1.12", None).await;
    let http = http_client();
    let mut cache = ReleaseCache::default();
    fetch_latest(&http, &m.base, "o/r", &mut cache, 1000, Lang::Ru).await.unwrap();
    assert_eq!(cache.release.as_ref().map(|r| r.version()), Some("0.1.12"));
    assert_eq!(cache.etag.as_deref(), Some("\"0.1.12\""));
    assert_eq!(cache.checked, 1000);
    // Второй запрос с If-None-Match: 304, релиз из кэша.
    fetch_latest(&http, &m.base, "o/r", &mut cache, 2000, Lang::Ru).await.unwrap();
    assert_eq!(cache.release.as_ref().map(|r| r.version()), Some("0.1.12"));
    assert_eq!(m.hits.load(Ordering::SeqCst), 2);
    // Лимит: ошибка, пауза до reset, следующий вызов GitHub не трогает; релиз из кэша не теряется.
    m.limited.store(true, Ordering::SeqCst);
    let now = now_secs();
    let e = fetch_latest(&http, &m.base, "o/r", &mut cache, now, Lang::Ru).await.unwrap_err();
    assert!(e.contains("ограничивает"), "{e}");
    assert!(cache.retry_after.is_some_and(|u| u > now + 500));
    assert!(fetch_latest(&http, &m.base, "o/r", &mut cache, now + 10, Lang::Ru).await.is_err());
    assert_eq!(m.hits.load(Ordering::SeqCst), 3);
    assert!(cache.release.is_some());
    // Другое зеркало — кэш с нуля.
    m.limited.store(false, Ordering::SeqCst);
    let _ = fetch_latest(&http, &m.base, "other/repo", &mut cache, now + 20, Lang::Ru).await;
    assert_eq!(cache.repo, "other/repo");
    assert!(cache.release.is_none());
}

#[tokio::test]
async fn download_checks_published_sha256() {
    let good = format!("{}  slvs-0.1.12-x64-setup.exe\n", {
        use sha2::{Digest, Sha256};
        Sha256::digest(ASSET_BODY).iter().map(|b| format!("{b:02x}")).collect::<String>()
    });
    let m = mock_github("o/r", "0.1.12", Some(good)).await;
    let http = http_client();
    let mut cache = ReleaseCache::default();
    fetch_latest(&http, &m.base, "o/r", &mut cache, 1, Lang::Ru).await.unwrap();
    let rel = cache.release.unwrap();
    let a = pick_asset(&rel, InstallKind::Nsis, "x86_64").unwrap();
    let sha = expected_sha256(&http, &rel, a, Lang::Ru).await.unwrap();
    assert!(sha.is_some());
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join(&a.name);
    let seen = AtomicUsize::new(0);
    download(&http, &a.browser_download_url, &dest, a.size, Lang::Ru, |n| seen.store(n as usize, Ordering::SeqCst)).await.unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), ASSET_BODY.len());
    verify_file(&dest, a.size, sha.as_deref(), Lang::Ru).unwrap();
    // Файл короче, чем обещает релиз, — сверка не проходит.
    assert!(verify_file(&dest, a.size + 1, sha.as_deref(), Lang::Ru).is_err());
    // Больше обещанного — скачивание обрывается, `.part` не остаётся.
    let e = download(&http, &a.browser_download_url, &dest, 3, Lang::Ru, |_| {}).await.unwrap_err();
    assert!(e.contains("больше"), "{e}");
    assert!(!tmp.path().join(format!("{}.part", a.name)).exists());
    // digest у DMG: «sha256:00» — не sha256, сверяется только размер.
    let dmg = pick_asset(&rel, InstallKind::Dmg, "aarch64").unwrap();
    assert_eq!(expected_sha256(&http, &rel, dmg, Lang::Ru).await.unwrap(), None);
}

fn updater_for(tmp: &Path, version: &str, base: &str, p: Probe) -> Arc<Updater> {
    Updater::with(tmp.to_path_buf(), Bus::new(), None, version.into(), base.into(), Some("o/r".into()), Some(p))
}

#[tokio::test]
async fn binary_install_offers_newer_release_only() {
    let m = mock_github("o/r", "0.1.12", None).await;
    let tmp = tempfile::tempdir().unwrap();
    let win = probe("windows", "x86_64", r"C:\Users\u\AppData\Local\S.L.V.S\slvs.exe");
    let u = updater_for(tmp.path(), "0.1.11", &m.base, win.clone());
    let c = u.check().await.expect("готовая сборка проверяет релизы");
    assert!(c.available, "{c:?}");
    assert_eq!((c.current.as_str(), c.latest.as_str(), c.kind.as_str()), ("0.1.11", "0.1.12", "nsis"));
    assert_eq!(c.notes, "Исправления");
    assert_eq!(c.asset.as_deref(), Some("slvs-0.1.12-x64-setup.exe"));
    assert_eq!(c.command, None);
    let s = u.status().await;
    assert!(s.configured && s.can_apply && s.blocked.is_none(), "{s:?}");
    // Фоновая проверка в течение часа не ходит в GitHub: ответ из update-release.json.
    let hits = m.hits.load(Ordering::SeqCst);
    let again = updater_for(tmp.path(), "0.1.11", &m.base, win.clone());
    let c2 = again.check_release(InstallKind::Nsis, false).await;
    assert_eq!(c2.latest, "0.1.12");
    assert_eq!(m.hits.load(Ordering::SeqCst), hits);

    // Уже стоит эта версия — нечего предлагать.
    let tmp2 = tempfile::tempdir().unwrap();
    let same = updater_for(tmp2.path(), "0.1.12", &m.base, win);
    let c = same.check().await.unwrap();
    assert!(!c.available);
    assert!(!same.status().await.can_apply);

    // Scoop, Homebrew, Arch — команда вместо кнопки.
    for (p, cmd) in [
        (Probe { scoop: true, ..probe("windows", "x86_64", r"C:\x\slvs.exe") }, "scoop update slvs"),
        (Probe { brew: true, ..probe("macos", "aarch64", "/Applications/S.L.V.S..app/Contents/MacOS/slvs") }, "brew upgrade --cask slvs"),
    ] {
        let t = tempfile::tempdir().unwrap();
        let u = updater_for(t.path(), "0.1.11", &m.base, p);
        let c = u.check().await.unwrap();
        assert!(c.available);
        assert_eq!(c.command.as_deref(), Some(cmd));
        let s = u.status().await;
        assert!(s.configured && !s.can_apply);
        let e = u.apply_binary(Box::new(|| {})).await.unwrap_err();
        assert!(e.contains(cmd), "{e}");
    }
    // DMG, запущенный из образа диска, — кнопка недоступна, причина в плашке.
    let t = tempfile::tempdir().unwrap();
    let u = updater_for(t.path(), "0.1.11", &m.base, probe("macos", "aarch64", "/Volumes/S.L.V.S./S.L.V.S..app/Contents/MacOS/slvs"));
    u.check().await.unwrap();
    let s = u.status().await;
    assert!(!s.can_apply && s.blocked.as_deref().is_some_and(|b| b.contains("Программы")), "{s:?}");
    // Сборка из target — ни проверки, ни плашки.
    let t = tempfile::tempdir().unwrap();
    let u = updater_for(t.path(), "0.1.11", &m.base, probe("linux", "x86_64", "/w/desk-rs/target/release/slvs"));
    assert!(u.check().await.is_none());
    assert!(!u.status().await.configured);
    // Сборка без SLVS_PUBLIC_REPO (не из release.yml зеркала) — тоже молчит.
    let hits = m.hits.load(Ordering::SeqCst);
    let t = tempfile::tempdir().unwrap();
    let u = Updater::with(t.path().into(), Bus::new(), None, "0.1.11".into(), m.base.clone(), None, Some(probe("windows", "x86_64", r"C:\x\slvs.exe")));
    assert!(u.check().await.is_none());
    assert!(!u.status().await.configured);
    assert_eq!(m.hits.load(Ordering::SeqCst), hits, "без зеркала GitHub не спрашивают");
}

#[tokio::test]
async fn helper_result_after_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let win = probe("windows", "x86_64", r"C:\x\slvs.exe");
    let log = tmp.path().join("update.log");
    let run = |to: &str| RunInfo { started: now_secs(), from: "0.1.11".into(), to: to.into(), log: log.to_string_lossy().into_owned(), spawned: true, ..Default::default() };
    // Помощник ещё работает — «перезапуск».
    std::fs::write(&log, "== Установщик\n").unwrap();
    let u = updater_for(tmp.path(), "0.1.11", "http://127.0.0.1:9", win.clone());
    u.write_json(BIN_RUN_FILE, &run("0.1.12"));
    assert_eq!(u.status().await.state, "restarting");
    // Установщик вернул ошибку — прежняя версия работает, причина в плашке.
    std::fs::write(&log, "== Установщик\n##SLVS-EXIT 2 1\n").unwrap();
    let s = u.status().await;
    assert_eq!(s.state, "failed");
    assert!(s.run_error.as_deref().is_some_and(|e| e.contains("код 2")), "{s:?}");
    // Успех: запущена новая версия — «обновлено», запись убрана.
    std::fs::write(&log, "##SLVS-EXIT 0 1\n").unwrap();
    let new = updater_for(tmp.path(), "0.1.12", "http://127.0.0.1:9", win.clone());
    let s = new.status().await;
    assert_eq!(s.state, "idle");
    assert_eq!(s.updated.as_ref().map(|u| (u.from.as_str(), u.to.as_str())), Some(("0.1.11", "0.1.12")));
    assert!(!tmp.path().join(BIN_RUN_FILE).exists());
    // Код 0, а запущена прежняя версия — это не успех.
    u.write_json(BIN_RUN_FILE, &run("0.1.13"));
    assert_eq!(u.status().await.state, "failed");
    // Ошибка до запуска помощника (скачивание, sha256).
    u.write_json(BIN_RUN_FILE, &RunInfo { error: Some("sha256 не совпадает".into()), ..run("0.1.13") });
    let s = u.status().await;
    assert_eq!((s.state, s.run_error.as_deref()), ("failed", Some("sha256 не совпадает")));
}

#[test]
fn helpers_keep_old_version_on_failure() {
    // macOS: при ошибке замены прежний .app возвращается и открывается; код выхода не 0.
    assert!(MACOS_HELPER.contains(r#"mv "$app.prev" "$app"; reopen "$app"; exit 1"#));
    assert!(MACOS_HELPER.contains("kill -TERM \"$pid\""));
    // Windows: тихая установка, код выхода — в журнал до запуска приложения, при ошибке — прежнее.
    let exit = WINDOWS_HELPER.find("##SLVS-EXIT").unwrap();
    let start = WINDOWS_HELPER.rfind("Start-Process -FilePath $Exe").unwrap();
    assert!(exit < start);
    assert!(WINDOWS_HELPER.contains("'/S', '/UPDATE'"));
    assert_eq!(bin_progress(0, 50, 100), 0.45);
    assert_eq!(bin_progress(3, 0, 0), 1.0);
}

#[tokio::test]
async fn failed_download_check_keeps_old_version_and_reports() {
    let m = mock_github("o/r", "0.1.12", Some(format!("{}  x\n", "0".repeat(64)))).await;
    let tmp = tempfile::tempdir().unwrap();
    let u = updater_for(tmp.path(), "0.1.11", &m.base, probe("windows", "x86_64", r"C:\x\slvs.exe"));
    u.check().await.unwrap();
    let exited = Arc::new(AtomicBool::new(false));
    let e = exited.clone();
    u.apply_binary(Box::new(move || e.store(true, Ordering::SeqCst))).await.unwrap();
    // Второе нажатие, пока идёт первое, — отказ.
    assert_eq!(u.apply_binary(Box::new(|| {})).await.unwrap_err(), ALREADY);
    let mut s = u.status().await;
    for _ in 0..100 {
        if s.state == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        s = u.status().await;
    }
    assert_eq!(s.state, "failed", "{s:?}");
    assert!(s.run_error.as_deref().is_some_and(|e| e.contains("sha256")), "{s:?}");
    assert!(s.can_apply, "можно повторить");
    assert!(!exited.load(Ordering::SeqCst), "до закрытия приложения не дошло");
    assert!(s.log_path.as_deref().is_some_and(|p| std::fs::read_to_string(p).unwrap().contains("Ошибка")));
}
