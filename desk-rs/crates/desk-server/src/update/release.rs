//! Готовые сборки (DMG, установщик Windows, пакет Arch, Scoop, Homebrew): как поставлено приложение,
//! последний релиз публичного зеркала на GitHub, сравнение версий, файл релиза под платформу,
//! скачивание и сверка размера и sha256. Установка и перезапуск — `binary.rs`.
//!
//! * Зеркало — [`PUBLIC_REPO`]: `SLVS_PUBLIC_REPO` при сборке. Его задаёт release.yml зеркала (свой
//!   `github.repository`), так что DMG, установщик и пакет смотрят в тот репозиторий, где выпущены; в
//!   исходниках ника нет (снимок проверяет `private_check.py`). Сборка без него релизы не проверяет.
//! * GitHub API — без токена: ответ и `ETag` хранятся в `DATA_DIR/update-release.json` (запрос с
//!   `If-None-Match`, 304 лимит не тратит), при исчерпанном лимите — пауза до `x-ratelimit-reset`.

use super::*;

/// Зеркало (`owner/repo`), из релизов которого обновляются готовые сборки: `SLVS_PUBLIC_REPO` при
/// сборке (release.yml зеркала). Значение по умолчанию — только в `publish-public.sh`.
pub const PUBLIC_REPO: Option<&str> = match option_env!("SLVS_PUBLIC_REPO") {
    Some(r) if !r.is_empty() => Some(r),
    _ => None,
};

pub const GITHUB_API: &str = "https://api.github.com";
pub const RELEASE_FILE: &str = "update-release.json";
/// Фоновая проверка релизов — не чаще раза в час.
pub const RELEASE_EVERY_SECS: i64 = 60 * 60;
/// Заметки релиза в статусе — не длиннее (символов).
const NOTES_MAX: usize = 4000;

// ---------- как поставлено приложение ----------

/// Как поставлено приложение.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Клон исходников и `install.json` (`install-linux.sh`, `install-macos.sh`) — обновление из git.
    Source,
    /// Установщик NSIS на Windows: скачать новый и запустить тихо.
    Nsis,
    /// Scoop на Windows: обновляет сам Scoop.
    Scoop,
    /// `.app` из DMG на macOS: заменить `.app`.
    Dmg,
    /// Homebrew cask на macOS: обновляет сам brew.
    Brew,
    /// Пакет Arch (`/usr/bin/slvs`): нужен root — только команда.
    Arch,
    /// Сборка из `target/` (разработка, стенды): релизы не проверяются.
    Dev,
    /// Иначе (AppImage без `install.json` и т. п.): обновления из программы нет.
    Unknown,
}

impl InstallKind {
    pub fn key(self) -> &'static str {
        match self {
            InstallKind::Source => "source",
            InstallKind::Nsis => "nsis",
            InstallKind::Scoop => "scoop",
            InstallKind::Dmg => "dmg",
            InstallKind::Brew => "brew",
            InstallKind::Arch => "arch",
            InstallKind::Dev => "dev",
            InstallKind::Unknown => "unknown",
        }
    }

    /// Готовая сборка, для которой проверяются релизы зеркала.
    pub fn checks_releases(self) -> bool {
        matches!(self, InstallKind::Nsis | InstallKind::Scoop | InstallKind::Dmg | InstallKind::Brew | InstallKind::Arch)
    }

    /// Ставится кнопкой из программы (а не командой менеджера пакетов).
    pub fn self_installs(self) -> bool {
        matches!(self, InstallKind::Nsis | InstallKind::Dmg)
    }
}

/// Что известно об установке: из этого [`detect_kind`] выводит её вид.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    /// `std::env::consts::OS`: linux | macos | windows.
    pub os: String,
    /// `std::env::consts::ARCH`: x86_64 | aarch64.
    pub arch: String,
    /// Путь к запущенному бинарнику.
    pub exe: PathBuf,
    /// Есть `DATA_DIR/install.json`.
    pub source: bool,
    /// Есть `<scoop>/apps/slvs` (Scoop ставит тем же установщиком NSIS в тот же каталог).
    pub scoop: bool,
    /// Есть `<homebrew>/Caskroom/slvs` (cask кладёт `.app` в те же Программы).
    pub brew: bool,
}

impl Probe {
    /// Эта установка.
    pub fn current(data_dir: &Path) -> Probe {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let home = dirs::home_dir().unwrap_or_default();
        let mut scoop_roots: Vec<PathBuf> = [env("SCOOP"), env("SCOOP_GLOBAL")].into_iter().flatten().collect();
        scoop_roots.push(home.join("scoop"));
        if let Some(pd) = env("ProgramData") {
            scoop_roots.push(pd.join("scoop"));
        }
        let mut brew_roots: Vec<PathBuf> = env("HOMEBREW_PREFIX").into_iter().collect();
        brew_roots.extend([PathBuf::from("/opt/homebrew"), PathBuf::from("/usr/local")]);
        let os = std::env::consts::OS.to_string();
        Probe {
            // Ссылки (`/usr/bin/slvs`, Caskroom) — к настоящему пути; на Windows canonicalize дал бы `\\?\C:\…`.
            exe: std::env::current_exe().ok().map(|p| if cfg!(windows) { p } else { std::fs::canonicalize(&p).unwrap_or(p) }).unwrap_or_default(),
            source: data_dir.join(INSTALL_FILE).is_file(),
            scoop: os == "windows" && scoop_roots.iter().any(|r| r.join("apps").join("slvs").is_dir()),
            brew: os == "macos" && brew_roots.iter().any(|r| r.join("Caskroom").join("slvs").is_dir()),
            os,
            arch: std::env::consts::ARCH.to_string(),
        }
    }
}

/// Части пути без различия `/` и `\` (путь Windows разбирается и на Linux — в тестах).
fn parts(p: &Path) -> Vec<String> {
    p.to_string_lossy().split(['/', '\\']).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Бинарник из каталога сборки cargo: `…/target/{debug,release}/…` (в т. ч. `target/<триплет>/release`).
fn is_cargo_build(exe: &Path) -> bool {
    let p = parts(exe);
    p.iter().enumerate().any(|(i, s)| s == "target" && p[i + 1..].iter().take(2).any(|n| n == "debug" || n == "release"))
}

/// Пакет `.app`, внутри которого бинарник (`/Applications/S.L.V.S..app/Contents/MacOS/slvs`).
pub fn app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

pub fn detect_kind(p: &Probe) -> InstallKind {
    if p.source {
        return InstallKind::Source;
    }
    if is_cargo_build(&p.exe) {
        return InstallKind::Dev;
    }
    match p.os.as_str() {
        "windows" if p.scoop => InstallKind::Scoop,
        "windows" => InstallKind::Nsis,
        "macos" if p.brew => InstallKind::Brew,
        "macos" if app_bundle(&p.exe).is_some() => InstallKind::Dmg,
        "linux" if p.exe == Path::new("/usr/bin/slvs") || p.exe.starts_with("/usr/lib/slvs") => InstallKind::Arch,
        _ => InstallKind::Unknown,
    }
}

/// Почему `.app` нельзя заменить на месте: запущен из образа диска или из «переноса» Gatekeeper.
pub fn dmg_blocked(exe: &Path, lang: Lang) -> Option<String> {
    let s = exe.to_string_lossy();
    if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
        return Some(
            lang.tr(
                "S.L.V.S. запущен из образа диска: перенесите его в Программы (/Applications), запустите оттуда — и обновляйте кнопкой",
                "S.L.V.S. is running from the disk image: move it to Applications (/Applications), launch it from there — and update with the button",
            )
            .into(),
        );
    }
    None
}

/// Команда обновления, когда ставит не программа: менеджер пакетов или root. Пакет Arch — файлом:
/// `pacman -U <адрес>` требует подпись пакета.
pub fn manual_command(kind: InstallKind, asset: Option<&Asset>, lang: Lang) -> Option<String> {
    match kind {
        InstallKind::Scoop => Some("scoop update slvs".into()),
        InstallKind::Brew => Some("brew upgrade --cask slvs".into()),
        InstallKind::Arch => Some(match asset {
            Some(a) => format!("curl -fLO {} && sudo pacman -U ./{}", a.browser_download_url, a.name),
            None => lang
                .tr(
                    "sudo pacman -U ./slvs-<версия>-x86_64.pkg.tar.zst (файл — со страницы релиза)",
                    "sudo pacman -U ./slvs-<version>-x86_64.pkg.tar.zst (file from the release page)",
                )
                .into(),
        }),
        _ => None,
    }
}

// ---------- версии ----------

/// Версия `X.Y.Z[-метка]`; хвост `git describe` (`-N-gabc1234`) — сборка после тега X.Y.Z.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub core: (u64, u64, u64),
    /// Предварительная метка (`rc1`): такая версия младше X.Y.Z без метки.
    pub pre: Option<String>,
    /// Коммитов после тега (хвост `git describe`).
    pub post: u64,
}

pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches('v');
    let (core, rest) = match s.split_once('-') {
        Some((c, r)) => (c, Some(r)),
        None => (s, None),
    };
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let core = (it.next()??, it.next()??, it.next()??);
    if it.next().is_some() {
        return None;
    }
    let describe = rest.and_then(|r| {
        let (n, g) = r.split_once("-g")?;
        let hex = g.len() >= 4 && g.chars().all(|c| c.is_ascii_hexdigit());
        n.parse::<u64>().ok().filter(|_| hex)
    });
    Some(match (describe, rest) {
        (Some(post), _) => Version { core, pre: None, post },
        (None, Some(r)) if !r.is_empty() => Version { core, pre: Some(r.to_string()), post: 0 },
        _ => Version { core, pre: None, post: 0 },
    })
}

/// `latest` новее установленной `current`. Неразборчивая `latest` — не новее; неразборчивая `current`
/// (сборка без тегов) — старше любой версии.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let Some(l) = parse_version(latest) else { return false };
    let Some(c) = parse_version(current) else { return true };
    if l.core != c.core {
        return l.core > c.core;
    }
    match (&l.pre, &c.pre) {
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => a > b,
        // Тот же X.Y.Z: сборка после тега (`-N-g…`) уже не старше релиза.
        (None, None) => false,
    }
}

// ---------- релиз ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Asset {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub browser_download_url: String,
    /// `sha256:<hex>` — GitHub считает сам для новых файлов релиза.
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> &str {
        self.tag_name.trim_start_matches('v')
    }

    /// Заметки релиза: без пустых краёв, не длиннее [`NOTES_MAX`].
    pub fn notes(&self) -> String {
        let body = self.body.as_deref().unwrap_or("").trim();
        match body.char_indices().nth(NOTES_MAX) {
            Some((i, _)) => format!("{}…", &body[..i]),
            None => body.to_string(),
        }
    }
}

/// Окончание имени файла релиза для установки и платформы (`None` — сборки под неё не выпускаются).
pub fn asset_suffix(kind: InstallKind, arch: &str) -> Option<&'static str> {
    match (kind, arch) {
        (InstallKind::Nsis | InstallKind::Scoop, "x86_64") => Some("-x64-setup.exe"),
        (InstallKind::Dmg | InstallKind::Brew, "aarch64") => Some("-arm64.dmg"),
        (InstallKind::Arch, "x86_64") => Some("-x86_64.pkg.tar.zst"),
        _ => None,
    }
}

pub fn pick_asset<'a>(release: &'a Release, kind: InstallKind, arch: &str) -> Option<&'a Asset> {
    let suffix = asset_suffix(kind, arch)?;
    release.assets.iter().find(|a| a.name.starts_with("slvs-") && a.name.ends_with(suffix))
}

/// `.sha256` рядом с файлом релиза.
pub fn checksum_asset<'a>(release: &'a Release, asset: &Asset) -> Option<&'a Asset> {
    let want = format!("{}.sha256", asset.name);
    release.assets.iter().find(|a| a.name == want)
}

/// sha256 из файла `.sha256` (`<hex>  имя` или только `<hex>`).
pub fn parse_sha256(text: &str) -> Option<String> {
    let t = text.trim_start_matches('\u{feff}').split_whitespace().next()?;
    (t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit())).then(|| t.to_ascii_lowercase())
}

/// sha256 из поля `digest` файла релиза (`sha256:<hex>`).
pub fn digest_sha256(asset: &Asset) -> Option<String> {
    parse_sha256(asset.digest.as_deref()?.strip_prefix("sha256:")?)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Скачанный файл совпадает с файлом релиза: размер и (если известен) sha256.
pub fn verify_file(path: &Path, size: u64, sha256: Option<&str>, lang: Lang) -> Result<(), String> {
    let got = std::fs::metadata(path)
        .map_err(|e| match lang {
            Lang::Ru => format!("Нет скачанного файла {}: {e}", path.display()),
            Lang::En => format!("The downloaded file {} is missing: {e}", path.display()),
        })?
        .len();
    if size > 0 && got != size {
        return Err(match lang {
            Lang::Ru => format!("Размер скачанного файла {got} байт, а в релизе {size} — файл повреждён или скачан не целиком"),
            Lang::En => format!("The downloaded file is {got} bytes, but the release says {size} — the file is damaged or incomplete"),
        });
    }
    if let Some(want) = sha256 {
        let have = sha256_file(path).map_err(|e| match lang {
            Lang::Ru => format!("Не прочитать скачанный файл: {e}"),
            Lang::En => format!("Could not read the downloaded file: {e}"),
        })?;
        if !have.eq_ignore_ascii_case(want) {
            return Err(match lang {
                Lang::Ru => format!("sha256 скачанного файла {have} не совпадает с опубликованным {want} — файл не установлен"),
                Lang::En => format!("sha256 of the downloaded file {have} does not match the published {want} — the file was not installed"),
            });
        }
    }
    Ok(())
}

// ---------- GitHub ----------

/// `DATA_DIR/update-release.json`: последний ответ GitHub (ETag — для `If-None-Match`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseCache {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub release: Option<Release>,
    /// Последний запрос, секунды Unix.
    #[serde(default)]
    pub checked: i64,
    /// Лимит без токена исчерпан: до этого времени (секунды Unix) не спрашивать.
    #[serde(default)]
    pub retry_after: Option<i64>,
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("slvs-desk/", env!("SLVS_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

fn limit_text(until: i64, lang: Lang) -> String {
    let at = chrono::DateTime::from_timestamp(until, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    match lang {
        Lang::Ru => format!("GitHub ограничивает запросы без токена — следующая проверка после {at}"),
        Lang::En => format!("GitHub limits requests without a token — next check after {at}"),
    }
}

fn header<'a>(r: &'a reqwest::Response, name: &str) -> Option<&'a str> {
    r.headers().get(name).and_then(|v| v.to_str().ok())
}

/// Последний релиз (не черновик и не предварительный — так отвечает `/releases/latest`) в `cache`.
/// Нет релизов (404) — `cache.release = None`, это не ошибка.
pub async fn fetch_latest(http: &reqwest::Client, api: &str, repo: &str, cache: &mut ReleaseCache, now: i64, lang: Lang) -> Result<(), String> {
    if cache.repo != repo {
        *cache = ReleaseCache { repo: repo.to_string(), ..Default::default() };
    }
    if let Some(until) = cache.retry_after.filter(|u| *u > now) {
        return Err(limit_text(until, lang));
    }
    let url = format!("{}/repos/{repo}/releases/latest", api.trim_end_matches('/'));
    let mut req = http.get(&url).header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28").timeout(Duration::from_secs(30));
    if let (Some(etag), Some(_)) = (&cache.etag, &cache.release) {
        req = req.header("If-None-Match", etag);
    }
    let resp = req.send().await.map_err(|e| match lang {
        Lang::Ru => format!("GitHub недоступен: {e}"),
        Lang::En => format!("GitHub is unavailable: {e}"),
    })?;
    cache.checked = now;
    cache.retry_after = None;
    let status = resp.status().as_u16();
    match status {
        304 => Ok(()),
        200 => {
            let etag = header(&resp, "etag").map(str::to_string);
            let release: Release = resp.json().await.map_err(|e| match lang {
                Lang::Ru => format!("Непонятный ответ GitHub: {e}"),
                Lang::En => format!("Unexpected GitHub response: {e}"),
            })?;
            cache.etag = etag;
            cache.release = Some(release).filter(|r| !r.draft && !r.prerelease);
            Ok(())
        }
        404 => {
            cache.etag = None;
            cache.release = None;
            Ok(())
        }
        403 | 429 => {
            let reset = header(&resp, "x-ratelimit-reset").and_then(|s| s.parse::<i64>().ok());
            let after = header(&resp, "retry-after").and_then(|s| s.parse::<i64>().ok()).map(|s| now + s);
            let exhausted = header(&resp, "x-ratelimit-remaining") == Some("0");
            let until = after.or(reset.filter(|_| exhausted)).or(reset).unwrap_or(now + RELEASE_EVERY_SECS).max(now + 60);
            cache.retry_after = Some(until);
            Err(limit_text(until, lang))
        }
        _ => Err(match lang {
            Lang::Ru => format!("GitHub ответил {status} на {url}"),
            Lang::En => format!("GitHub answered {status} for {url}"),
        }),
    }
}

/// Короткий текстовый файл релиза (`.sha256`).
pub async fn fetch_text(http: &reqwest::Client, url: &str, lang: Lang) -> Result<String, String> {
    let resp = http.get(url).timeout(Duration::from_secs(60)).send().await.map_err(|e| format!("{url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url}: HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("{url}: {e}"))?;
    if bytes.len() > 64 * 1024 {
        return Err(match lang {
            Lang::Ru => format!("{url}: слишком большой файл"),
            Lang::En => format!("{url}: the file is too large"),
        });
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Ожидаемый sha256 файла релиза: из `.sha256` рядом, иначе из `digest` GitHub, иначе `None`
/// (тогда сверяется только размер).
pub async fn expected_sha256(http: &reqwest::Client, release: &Release, asset: &Asset, lang: Lang) -> Result<Option<String>, String> {
    if let Some(sum) = checksum_asset(release, asset) {
        let text = fetch_text(http, &sum.browser_download_url, lang).await.map_err(|e| match lang {
            Lang::Ru => format!("Не скачать {}: {e}", sum.name),
            Lang::En => format!("Could not download {}: {e}", sum.name),
        })?;
        return parse_sha256(&text).map(Some).ok_or_else(|| match lang {
            Lang::Ru => format!("В {} нет sha256", sum.name),
            Lang::En => format!("{} has no sha256", sum.name),
        });
    }
    Ok(digest_sha256(asset))
}

/// Скачать `url` в `dest` (через `<dest>.part`); `progress` — скачано байт. Больше `size` — ошибка.
pub async fn download(http: &reqwest::Client, url: &str, dest: &Path, size: u64, lang: Lang, progress: impl Fn(u64)) -> Result<(), String> {
    use tokio::io::AsyncWriteExt as _;
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let no_write = |e: std::io::Error| match lang {
        Lang::Ru => format!("Не записать {}: {e}", part.display()),
        Lang::En => format!("Could not write {}: {e}", part.display()),
    };
    let mut resp = http.get(url).send().await.map_err(|e| match lang {
        Lang::Ru => format!("Не скачать {url}: {e}"),
        Lang::En => format!("Could not download {url}: {e}"),
    })?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        return Err(match lang {
            Lang::Ru => format!("Не скачать {url}: HTTP {code}"),
            Lang::En => format!("Could not download {url}: HTTP {code}"),
        });
    }
    let mut file = tokio::fs::File::create(&part).await.map_err(|e| match lang {
        Lang::Ru => format!("Не создать {}: {e}", part.display()),
        Lang::En => format!("Could not create {}: {e}", part.display()),
    })?;
    let mut done = 0u64;
    loop {
        let chunk = match tokio::time::timeout(Duration::from_secs(90), resp.chunk()).await {
            Err(_) => Err(lang.tr("скачивание остановилось: 90 с без данных", "the download stalled: 90 s without data").to_string()),
            Ok(r) => r.map_err(|e| match lang {
                Lang::Ru => format!("скачивание оборвалось: {e}"),
                Lang::En => format!("the download broke off: {e}"),
            }),
        };
        let chunk = match chunk {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        done += chunk.len() as u64;
        if size > 0 && done > size {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(match lang {
                Lang::Ru => format!("Сервер отдал больше {size} байт — файл не тот"),
                Lang::En => format!("The server sent more than {size} bytes — wrong file"),
            });
        }
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(no_write(e));
        }
        progress(done);
    }
    file.flush().await.map_err(no_write)?;
    drop(file);
    std::fs::rename(&part, dest).map_err(|e| match lang {
        Lang::Ru => format!("Не переименовать {}: {e}", part.display()),
        Lang::En => format!("Could not rename {}: {e}", part.display()),
    })
}
