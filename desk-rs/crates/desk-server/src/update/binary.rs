//! Обновление готовой сборки по кнопке: проверка релиза зеркала, скачивание, сверка, установка и
//! перезапуск. Само ничего не ставится: в фоне — только проверка (`check_loop`, раз в час).
//!
//! * Windows (установщик NSIS): скачанный `slvs-X.Y.Z-x64-setup.exe` запускает помощник PowerShell
//!   ([`WINDOWS_HELPER`]) — он закрывает приложение, ставит тихо (`/S /UPDATE`) и запускает новое; код
//!   установщика не 0 — запускает прежнее (оно так и осталось установленным).
//! * macOS (`.app` из DMG): образ монтируется, `.app` копируется рядом со старым (`.<имя>.new`), с него
//!   снимается карантин — всё это до закрытия приложения; помощник ([`MACOS_HELPER`]) закрывает
//!   приложение, меняет `.app` местами (не вышло — возвращает прежний) и открывает.
//! * Arch, Scoop, Homebrew — ничего не ставится: в плашке команда ([`manual_command`]).
//!
//! Ошибка до запуска помощника — прежняя версия работает, причина — в плашке (`update-binary-run.json`
//! с `error`). Итог помощника — строка `##SLVS-EXIT код время` в журнале: его читает новое (или
//! вернувшееся прежнее) приложение.

use super::*;

/// Идущая или последняя неудачная установка готовой сборки (формат — [`RunInfo`]).
pub const BIN_RUN_FILE: &str = "update-binary-run.json";
/// Каталог скачанных файлов в `DATA_DIR`.
const DOWNLOADS: &str = "updates";
/// Помощник не отписался за это время — установка считается прерванной.
const RESTART_GIVE_UP_SECS: i64 = 10 * 60;

/// Этапы установки готовой сборки: ключ и подпись.
pub const BIN_STAGES: [(&str, &str); 4] = [("download", "Скачиваю"), ("verify", "Проверяю файл"), ("install", "Подготовка установки"), ("restart", "Перезапуск…")];
/// Подписи этапов по-английски — в том же порядке, что [`BIN_STAGES`].
const BIN_STAGES_EN: [&str; 4] = ["Downloading", "Verifying the file", "Preparing the installation", "Restarting…"];

/// Подпись этапа `i` из [`BIN_STAGES`] на языке панели.
fn bin_stage_label(i: usize, lang: Lang) -> &'static str {
    lang.tr(BIN_STAGES[i].1, BIN_STAGES_EN[i])
}

/// Помощник macOS: `bash helper pid app new`. Его запускает обёртка `spawn_detached` (замок, код выхода);
/// новое приложение открывается через секунду после выхода — когда код уже в журнале.
pub const MACOS_HELPER: &str = r#"set -u
pid="$1"; app="$2"; new="$3"
reopen() { (sleep 1; open -n "$1") >/dev/null 2>&1 & }
echo "== Закрываю S.L.V.S. (pid $pid)"
sleep 2
kill -TERM "$pid" 2>/dev/null || true
for _ in $(seq 1 60); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
kill -KILL "$pid" 2>/dev/null || true
echo "== Меняю $app"
rm -rf "$app.prev"
if ! mv "$app" "$app.prev"; then
  echo "Ошибка: не убрать прежнюю версию $app — она остаётся"
  rm -rf "$new"; reopen "$app"; exit 1
fi
if ! mv "$new" "$app"; then
  echo "Ошибка: не поставить новую версию — возвращаю прежнюю"
  rm -rf "$app"; mv "$app.prev" "$app"; reopen "$app"; exit 1
fi
rm -rf "$app.prev"
echo "== Открываю новую версию"
reopen "$app"
exit 0
"#;

/// Помощник Windows: `powershell -File helper.ps1 -AppPid … -Setup … -Exe … -Log …`.
/// Код выхода пишет сам — до запуска приложения, чтобы новое его уже видело.
pub const WINDOWS_HELPER: &str = r###"param([int]$AppPid, [string]$Setup, [string]$Exe, [string]$Log)
$ErrorActionPreference = 'Continue'
function Say([string]$t) { Add-Content -LiteralPath $Log -Value $t -Encoding UTF8 }
Say "== Закрываю S.L.V.S. (pid $AppPid)"
Start-Sleep -Seconds 2
$app = Get-Process -Id $AppPid -ErrorAction SilentlyContinue
if ($app) {
  Stop-Process -Id $AppPid -Force -ErrorAction SilentlyContinue
  $null = $app.WaitForExit(30000)
}
Say "== Установщик: $Setup /S /UPDATE"
$code = 1
try {
  # Не -Wait: он ждёт и детей, а установщик оставляет работать CLIProxyAPI.
  $p = Start-Process -FilePath $Setup -ArgumentList '/S', '/UPDATE' -PassThru
  $null = $p.Handle
  $p.WaitForExit()
  $code = $p.ExitCode
} catch {
  Say "Ошибка запуска установщика: $_"
}
if ($code -ne 0) { Say "Установщик вернул код $code — запускаю прежнюю версию" } else { Say "== Запускаю новую версию" }
Say "##SLVS-EXIT $code $([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())"
Start-Process -FilePath $Exe
"###;

/// Идёт установка готовой сборки (в памяти: до запуска помощника).
#[derive(Debug, Clone, Default)]
pub(super) struct BinRun {
    pub started: i64,
    /// Индекс в [`BIN_STAGES`].
    pub stage: usize,
    pub done: u64,
    pub total: u64,
}

/// Доля хода установки по этапу и скачанному.
pub fn bin_progress(stage: usize, done: u64, total: u64) -> f64 {
    match stage {
        0 if total > 0 => 0.9 * (done as f64 / total as f64).min(1.0),
        0 => 0.0,
        1 => 0.92,
        2 => 0.95,
        _ => 1.0,
    }
}

impl Updater {
    /// Как поставлено это приложение (в тестах — подменённое).
    pub fn probe(&self) -> Probe {
        self.probe.lock().unwrap().clone().unwrap_or_else(|| Probe::current(&self.data_dir))
    }

    pub fn install_kind(&self) -> InstallKind {
        detect_kind(&self.probe())
    }

    /// Готовая сборка, и известно зеркало с её релизами.
    pub fn tracks_releases(&self, kind: InstallKind) -> bool {
        kind.checks_releases() && self.repo.is_some()
    }

    fn release_cache(&self) -> ReleaseCache {
        self.read_json(RELEASE_FILE).unwrap_or_default()
    }

    /// Итог проверки готовой сборки по закэшированному релизу (без запроса).
    pub(super) fn release_result(&self, kind: InstallKind, cache: &ReleaseCache, error: Option<String>) -> CheckResult {
        let probe = self.probe();
        let mut r = CheckResult {
            current: self.version.clone(),
            repo: self.repo.clone().unwrap_or_default(),
            kind: kind.key().to_string(),
            checked_at: (cache.checked > 0).then(|| chrono::DateTime::from_timestamp(cache.checked, 0).map(|t| t.to_rfc3339()).unwrap_or_default()),
            error,
            ..Default::default()
        };
        let Some(rel) = &cache.release else { return r };
        r.latest = rel.version().to_string();
        r.available = is_newer(&r.latest, &r.current);
        r.notes = rel.notes();
        r.release_url = rel.html_url.clone();
        let asset = pick_asset(rel, kind, &probe.arch);
        r.asset = asset.map(|a| a.name.clone());
        r.command = manual_command(kind, asset, self.lang());
        r
    }

    /// Проверка релиза зеркала. `force` — по кнопке: запрос даже если час не прошёл (с `ETag`).
    pub(super) async fn check_release(&self, kind: InstallKind, force: bool) -> CheckResult {
        let _guard = self.check_lock.lock().await;
        self.inner.lock().unwrap().checking = true;
        let mut cache = self.release_cache();
        let now = now_secs();
        let repo = self.repo.clone().unwrap_or_default();
        let fresh = cache.repo == repo && now - cache.checked < RELEASE_EVERY_SECS;
        let error = if repo.is_empty() {
            None
        } else if force || !fresh {
            let r = fetch_latest(&self.http, &self.api_base, &repo, &mut cache, now, self.lang()).await;
            self.write_json(RELEASE_FILE, &cache);
            r.err()
        } else {
            None
        };
        let result = self.release_result(kind, &cache, error);
        let mut inner = self.inner.lock().unwrap();
        inner.checking = false;
        inner.check = Some(result.clone());
        result
    }

    /// Почему готовую сборку нельзя поставить кнопкой (`None` — можно или ставит не программа).
    fn bin_blocked(&self, kind: InstallKind, c: &CheckResult) -> Option<String> {
        if !kind.self_installs() || !c.available {
            return None;
        }
        if c.asset.is_none() {
            let arch = self.probe().arch;
            return Some(match self.lang() {
                Lang::Ru => format!("В релизе {} нет сборки для этой платформы ({arch}) — скачайте подходящую вручную", c.latest),
                Lang::En => format!("Release {} has no build for this platform ({arch}) — download a suitable one manually", c.latest),
            });
        }
        if kind == InstallKind::Dmg {
            return dmg_blocked(&self.probe().exe, self.lang());
        }
        None
    }

    /// Статус готовой сборки для интерфейса (без `install.json`).
    pub(super) fn binary_status(&self, kind: InstallKind) -> UpdateStatus {
        if !self.tracks_releases(kind) {
            return UpdateStatus { state: "idle", ..Default::default() };
        }
        let mut s = UpdateStatus { configured: true, state: "idle", ..Default::default() };
        let run = {
            let inner = self.inner.lock().unwrap();
            s.checking = inner.checking;
            s.check = inner.check.clone().unwrap_or_else(|| self.release_result(kind, &self.release_cache(), None));
            inner.bin.clone()
        };
        s.blocked = self.bin_blocked(kind, &s.check);
        s.can_apply = kind.self_installs() && s.check.available && s.blocked.is_none() && s.check.error.is_none();
        if let Some(run) = run {
            let i = run.stage.min(BIN_STAGES.len() - 1);
            let key = BIN_STAGES[i].0;
            s.state = if key == "restart" { "restarting" } else { "building" };
            s.stage = Some(StageInfo { key: key.into(), index: run.stage + 1, total: BIN_STAGES.len(), label: bin_stage_label(i, self.lang()).into() });
            s.progress = bin_progress(run.stage, run.done, run.total);
            let elapsed = (now_secs() - run.started).max(0) as u64;
            s.elapsed_sec = Some(elapsed);
            if run.stage == 0 && run.done > 0 && run.total > run.done && elapsed > 0 {
                s.eta_sec = Some((run.total - run.done) * elapsed / run.done);
            }
            s.run_started = Some(run.started);
            s.can_apply = false;
        } else {
            self.fill_bin_run(&mut s);
        }
        // После `fill_bin_run`: успешная установка записывается туда.
        s.updated = self.history().updated.filter(|u| now_secs() - u.at < UPDATED_FRESH_SECS);
        s
    }

    /// Итог прошлой установки по `update-binary-run.json` и журналу помощника.
    fn fill_bin_run(&self, s: &mut UpdateStatus) {
        let Some(run) = self.read_json::<RunInfo>(BIN_RUN_FILE) else { return };
        let log_text = std::fs::read_to_string(&run.log).unwrap_or_default();
        let lang = self.lang();
        s.run_started = Some(run.started);
        s.log_path = Some(run.log.clone());
        s.log_tail = tail_lines(&log_text, LOG_TAIL);
        if let Some(err) = &run.error {
            s.state = "failed";
            s.run_error = Some(err.clone());
            return;
        }
        if !run.spawned {
            return;
        }
        match parse_log(&log_text).exit {
            Some((0, _)) if !is_newer(&run.to, &self.version) => {
                let old = self.history();
                let updated = Updated { from: run.from.clone(), to: self.version.clone(), at: now_secs(), rollback: false };
                self.write_json(HISTORY_FILE, &History { updated: Some(updated), ..old });
                let _ = std::fs::remove_file(self.data_dir.join(BIN_RUN_FILE));
                self.inner.lock().unwrap().check = None;
            }
            Some((0, _)) => {
                s.state = "failed";
                s.run_error = Some(match lang {
                    Lang::Ru => format!("Установка прошла, но запущена прежняя версия {} — поставьте {} вручную", self.version, run.to),
                    Lang::En => format!("The installation finished, but the previous version {} is running — install {} manually", self.version, run.to),
                });
            }
            Some((code, _)) => {
                s.state = "failed";
                s.run_error = Some(match lang {
                    Lang::Ru => format!("Установка не удалась (код {code}) — работает прежняя версия"),
                    Lang::En => format!("The installation failed (code {code}) — the previous version is running"),
                });
            }
            None if now_secs() - run.started < RESTART_GIVE_UP_SECS => {
                s.state = "restarting";
                s.progress = 1.0;
                s.stage = Some(StageInfo { key: "restart".into(), index: BIN_STAGES.len(), total: BIN_STAGES.len(), label: bin_stage_label(3, lang).into() });
            }
            None => {
                s.state = "failed";
                s.run_error = Some(lang.tr("Установка прервалась — работает прежняя версия", "The installation was interrupted — the previous version is running").into());
            }
        }
    }

    fn set_bin(&self, f: impl FnOnce(&mut BinRun)) {
        if let Some(b) = self.inner.lock().unwrap().bin.as_mut() {
            f(b);
        }
    }

    /// «Обновить» для готовой сборки: проверка, затем в фоне — скачивание, сверка, подготовка и
    /// помощник. `before_exit` — перед запуском помощника (снимок для продолжения работы).
    pub async fn apply_binary(self: &Arc<Self>, before_exit: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        let kind = self.install_kind();
        let lang = self.lang();
        if !self.tracks_releases(kind) {
            return Err(lang
                .tr(
                    "Эта установка не обновляется из программы: скачайте новую версию со страницы релизов",
                    "This installation is not updated from the app: download the new version from the releases page",
                )
                .into());
        }
        if self.inner.lock().unwrap().bin.is_some() || self.applying.swap(true, Ordering::SeqCst) {
            return Err(already(lang).into());
        }
        let _applying = Applying(&self.applying);
        let check = self.check_release(kind, false).await;
        if let Some(e) = &check.error {
            return Err(check_failed(e, lang));
        }
        if !check.available {
            return Err(up_to_date(lang).into());
        }
        if let Some(cmd) = &check.command {
            return Err(match lang {
                Lang::Ru => format!("Эту установку обновляет менеджер пакетов: {cmd}"),
                Lang::En => format!("This installation is updated by the package manager: {cmd}"),
            });
        }
        if let Some(b) = self.bin_blocked(kind, &check) {
            return Err(b);
        }
        let cache = self.release_cache();
        let release = cache.release.ok_or(lang.tr("Нет данных о релизе — нажмите «Проверить обновления»", "No release data — press \"Check for updates\""))?;
        let asset = pick_asset(&release, kind, &self.probe().arch)
            .cloned()
            .ok_or(lang.tr("В релизе нет сборки для этой платформы", "The release has no build for this platform"))?;
        let logs = self.data_dir.join("logs");
        let _ = std::fs::create_dir_all(&logs);
        let log = logs.join(format!("update-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let run = RunInfo { started: now_secs(), from: self.version.clone(), to: release.version().to_string(), log: log.to_string_lossy().into_owned(), ..Default::default() };
        append(&log, &format!("== S.L.V.S.: обновление {} → {} ({})\n", run.from, run.to, asset.name));
        let _ = std::fs::remove_file(self.data_dir.join(BIN_RUN_FILE));
        self.inner.lock().unwrap().bin = Some(BinRun { started: run.started, stage: 0, done: 0, total: asset.size });
        self.bus.emit(DeskEvent::UpdateChanged { manual: false });
        let me = self.clone();
        tokio::spawn(async move {
            let result = me.install_release(kind, &release, &asset, &run, before_exit).await;
            if let Err(e) = result {
                append(Path::new(&run.log), &format!("Ошибка: {e}\n"));
                me.write_json(BIN_RUN_FILE, &RunInfo { error: Some(e), ..run });
            }
            me.inner.lock().unwrap().bin = None;
            me.bus.emit(DeskEvent::UpdateChanged { manual: false });
        });
        Ok(())
    }

    /// Скачать, сверить, подготовить и запустить помощника. Ошибка — прежняя версия на месте.
    async fn install_release(&self, kind: InstallKind, release: &Release, asset: &Asset, run: &RunInfo, before_exit: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        let log = Path::new(&run.log);
        let lang = self.lang();
        let dir = self.data_dir.join(DOWNLOADS);
        // Прежние скачанные файлы больше не нужны.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| match lang {
            Lang::Ru => format!("Не создать {}: {e}", dir.display()),
            Lang::En => format!("Could not create {}: {e}", dir.display()),
        })?;
        let file = dir.join(&asset.name);
        let sha = expected_sha256(&self.http, release, asset, lang).await?;
        append(log, &format!("== Скачиваю {} ({} байт)\n", asset.browser_download_url, asset.size));
        download(&self.http, &asset.browser_download_url, &file, asset.size, lang, |done| self.set_bin(|b| b.done = done)).await?;
        self.set_bin(|b| b.stage = 1);
        append(log, &format!("== Сверка: размер {}, sha256 {}\n", asset.size, sha.as_deref().unwrap_or("не опубликован — только размер")));
        let (f, size, want) = (file.clone(), asset.size, sha.clone());
        tokio::task::spawn_blocking(move || verify_file(&f, size, want.as_deref(), lang)).await.map_err(|e| e.to_string())??;
        self.set_bin(|b| b.stage = 2);
        let exe = self.probe().exe;
        let pid = std::process::id();
        match kind {
            InstallKind::Dmg => {
                let app = app_bundle(&exe).ok_or(lang.tr("Не найден .app запущенного приложения", "The .app of the running application was not found"))?;
                let new = stage_dmg(&file, &dir, &app, log, lang).await?;
                self.spawn_helper(run, before_exit, |lock| {
                    let script = dir.join("install.sh");
                    std::fs::write(&script, MACOS_HELPER).map_err(|e| no_write(&script, e, lang))?;
                    let env: Vec<(String, String)> = std::env::vars().collect();
                    let args = [pid.to_string(), app.to_string_lossy().into_owned(), new.to_string_lossy().into_owned()];
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    spawn_detached(&script, &args, &dir, lock, log, &env).map_err(|e| match lang {
                        Lang::Ru => format!("Не запустить установку: {e}"),
                        Lang::En => format!("Could not start the installation: {e}"),
                    })
                })
            }
            InstallKind::Nsis => self.spawn_helper(run, before_exit, |_| {
                let script = dir.join("install.ps1");
                // BOM: Windows PowerShell 5 без него читает скрипт в кодировке ANSI.
                std::fs::write(&script, format!("\u{feff}{WINDOWS_HELPER}")).map_err(|e| no_write(&script, e, lang))?;
                spawn_windows_helper(&script, pid, &file, &exe, log).map_err(|e| match lang {
                    Lang::Ru => format!("Не запустить установщик: {e}"),
                    Lang::En => format!("Could not start the installer: {e}"),
                })
            }),
            _ => Err(lang.tr("Эту установку обновляет менеджер пакетов", "This installation is updated by the package manager").into()),
        }
    }

    /// Отметка «помощник запущен» и снимок — до запуска: помощник закрывает приложение.
    fn spawn_helper(&self, run: &RunInfo, before_exit: Box<dyn FnOnce() + Send>, spawn: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
        self.set_bin(|b| b.stage = 3);
        self.write_json(BIN_RUN_FILE, &RunInfo { spawned: true, ..run.clone() });
        before_exit();
        if let Err(e) = spawn(&self.lock_path()) {
            self.write_json(BIN_RUN_FILE, run);
            return Err(e);
        }
        Ok(())
    }
}

fn no_write(path: &Path, e: std::io::Error, lang: Lang) -> String {
    match lang {
        Lang::Ru => format!("Не записать {}: {e}", path.display()),
        Lang::En => format!("Could not write {}: {e}", path.display()),
    }
}

async fn run_tool(program: &str, args: &[&str], log: &Path) -> Result<String, String> {
    append(log, &format!("$ {program} {}\n", args.join(" ")));
    let out = desk_claude::command::tokio_command(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("{program}: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    append(log, &text);
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("{program} {}: {}", args.first().unwrap_or(&""), first_lines(&text, 3)))
    }
}

/// Новый `.app` рядом со старым: смонтировать DMG, скопировать `.app` в `.<имя>.new` (тот же диск —
/// замена переименованием), снять карантин, отмонтировать. Возвращает путь копии.
async fn stage_dmg(dmg: &Path, dir: &Path, app: &Path, log: &Path, lang: Lang) -> Result<PathBuf, String> {
    let mnt = dir.join("mnt");
    let _ = std::fs::create_dir_all(&mnt);
    let (dmg_s, mnt_s) = (dmg.to_string_lossy().into_owned(), mnt.to_string_lossy().into_owned());
    run_tool("hdiutil", &["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", &mnt_s, &dmg_s], log).await?;
    let result = async {
        let src = std::fs::read_dir(&mnt)
            .map_err(|e| match lang {
                Lang::Ru => format!("Не прочитать образ: {e}"),
                Lang::En => format!("Could not read the image: {e}"),
            })?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "app"))
            .ok_or(lang.tr("В образе нет .app", "The image has no .app"))?;
        let parent = app.parent().ok_or(lang.tr("У .app нет папки", "The .app has no parent folder"))?;
        let name = app.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let new = parent.join(format!(".{name}.new"));
        let _ = std::fs::remove_dir_all(&new);
        let (src_s, new_s) = (src.to_string_lossy().into_owned(), new.to_string_lossy().into_owned());
        if let Err(e) = run_tool("ditto", &[&src_s, &new_s], log).await {
            let _ = std::fs::remove_dir_all(&new);
            return Err(match lang {
                Lang::Ru => format!("Не скопировать новую версию в {}: {e} (нет прав на запись?)", parent.display()),
                Lang::En => format!("Could not copy the new version to {}: {e} (no write permission?)", parent.display()),
            });
        }
        let _ = run_tool("xattr", &["-dr", "com.apple.quarantine", &new_s], log).await;
        Ok(new)
    }
    .await;
    if run_tool("hdiutil", &["detach", &mnt_s], log).await.is_err() {
        let _ = run_tool("hdiutil", &["detach", "-force", &mnt_s], log).await;
    }
    result
}

/// Помощник PowerShell отдельным процессом без окна: переживает закрытие приложения.
fn spawn_windows_helper(script: &Path, pid: u32, setup: &Path, exe: &Path, log: &Path) -> std::io::Result<()> {
    let mut cmd = desk_claude::command::std_command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(script)
        .arg("-AppPid")
        .arg(pid.to_string())
        .arg("-Setup")
        .arg(setup)
        .arg("-Exe")
        .arg(exe)
        .arg("-Log")
        .arg(log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW.
        cmd.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
    }
    cmd.spawn().map(|_| ())
}
