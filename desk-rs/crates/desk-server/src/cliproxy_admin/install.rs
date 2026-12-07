//! Установка и обновление из релизов GitHub `router-for-me/CLIProxyAPI`: архив под эту ОС и
//! архитектуру, проверка SHA-256 по `checksums.txt`, замена программы с копией прежней и откат,
//! если новая версия не запустилась.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::core::{generate_key, read_keys, write_key, AdminState, Ctx, BINARY, CLIENT_KEY, MANAGEMENT_KEY};
use super::detect::{self, Detected};
use super::{service, yaml_edit as y};

const MAX_ARCHIVE: usize = 200 * 1024 * 1024;
const LATEST_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Latest {
    pub version: String,
    pub url: String,
    pub asset: Option<String>,
    pub checksums: bool,
}

static LATEST: Lazy<Mutex<Option<(Instant, String, Latest)>>> = Lazy::new(|| Mutex::new(None));

/// Архитектура в именах архивов CLIProxyAPI.
pub fn asset_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("amd64"),
        "aarch64" => Some("aarch64"),
        _ => None,
    }
}

/// Система в именах архивов CLIProxyAPI: Rust зовёт macOS `macos`, а релизы — `darwin`.
pub fn asset_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    }
}

/// Архив этой платформы: `CLIProxyAPI_<v>_<os>_<arch>.tar.gz` (сборка с плагинами, glibc 2.17),
/// у Windows — `.zip`; если сборки с плагинами нет (FreeBSD aarch64) — `_no-plugin`.
pub fn pick_asset<'a>(rel: &'a Release, os: &str, arch: &str) -> Option<&'a Asset> {
    let ver = rel.tag_name.trim_start_matches('v');
    for flavor in ["", "_no-plugin"] {
        for ext in [".tar.gz", ".zip"] {
            let exact = format!("CLIProxyAPI_{ver}_{os}_{arch}{flavor}{ext}");
            let tail = format!("_{os}_{arch}{flavor}{ext}");
            let found = rel.assets.iter().find(|a| a.name == exact).or_else(|| rel.assets.iter().find(|a| a.name.starts_with("CLIProxyAPI_") && a.name.ends_with(&tail)));
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

/// Строка `checksums.txt` (вывод sha256sum) для файла.
pub fn checksum_for(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let sum = it.next()?;
        let file = it.next()?.trim_start_matches('*');
        (file == name && sum.len() == 64).then(|| sum.to_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Сравнение версий `6.10.2` > `6.9.9` (по числам; хвосты вроде `-rc1` — меньше).
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> { s.trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect() };
    parse(a) > parse(b)
}

async fn fetch_release(ctx: &Ctx) -> anyhow::Result<Release> {
    let mut req = ctx
        .http
        .get(format!("{}/releases/latest", ctx.github_api))
        .header("user-agent", "slvs-desk")
        .header("accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(15));
    // Без ключа GitHub даёт 60 запросов в час на адрес — в CI общий адрес раннера их съедает.
    if let Some(t) = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty()) {
        req = req.bearer_auth(t);
    }
    let res = req
        .send()
        .await
        .context("GitHub не ответил")?;
    if !res.status().is_success() {
        bail!("GitHub ответил {}", res.status().as_u16());
    }
    res.json().await.context("ответ GitHub не разобрать")
}

/// Последняя версия (кэш 30 мин).
pub async fn latest(ctx: &Ctx, fresh: bool) -> anyhow::Result<Latest> {
    if !fresh {
        if let Some((at, api, l)) = LATEST.lock().unwrap().clone() {
            if at.elapsed() < LATEST_TTL && api == ctx.github_api {
                return Ok(l);
            }
        }
    }
    let rel = fetch_release(ctx).await?;
    let l = Latest {
        version: rel.tag_name.trim_start_matches('v').to_string(),
        url: rel.html_url.clone(),
        asset: asset_arch().and_then(|a| pick_asset(&rel, asset_os(), a)).map(|a| a.name.clone()),
        checksums: rel.assets.iter().any(|a| a.name == "checksums.txt"),
    };
    *LATEST.lock().unwrap() = Some((Instant::now(), ctx.github_api.clone(), l.clone()));
    Ok(l)
}

async fn download(ctx: &Ctx, url: &str, max: usize) -> anyhow::Result<Vec<u8>> {
    if !url.starts_with(&ctx.download_prefix) {
        bail!("Адрес не из официальных релизов: {url}");
    }
    let res = ctx.http.get(url).header("user-agent", "slvs-desk").timeout(Duration::from_secs(300)).send().await.with_context(|| format!("не скачать {url}"))?;
    if !res.status().is_success() {
        bail!("{url}: HTTP {}", res.status().as_u16());
    }
    // Редирект GitHub ведёт на objects.githubusercontent.com: проверяем исходный адрес, не конечный.
    let bytes = res.bytes().await.context("загрузка оборвалась")?;
    if bytes.len() > max {
        bail!("Файл больше {} МБ", max / 1024 / 1024);
    }
    Ok(bytes.to_vec())
}

/// Куда ставить: на место существующей программы (если папка пользовательская и доступна для
/// записи), иначе — в папку панели.
pub fn target_path(ctx: &Ctx, d: &Detected) -> anyhow::Result<PathBuf> {
    if let Some(b) = &d.binary {
        let dir = b.parent().unwrap_or(Path::new("/"));
        let writable = std::fs::metadata(dir).is_ok_and(|m| !m.permissions().readonly()) && tempfile_probe(dir);
        if !writable || !b.starts_with(&ctx.home) {
            bail!("CLIProxy стоит в {} — эту папку панель не меняет (обновите его тем же способом, каким ставили)", b.display());
        }
        return Ok(b.clone());
    }
    Ok(ctx.install_dir().join(BINARY))
}

fn tempfile_probe(dir: &Path) -> bool {
    let p = dir.join(format!(".slvs-write-test-{}", std::process::id()));
    let ok = std::fs::write(&p, b"").is_ok();
    let _ = std::fs::remove_file(&p);
    ok
}

#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub version: String,
    pub path: PathBuf,
    pub checksum: String,
    pub previous: Option<String>,
    pub restarted: bool,
    pub created_config: Option<PathBuf>,
    pub notes: Vec<String>,
}

/// Установить или обновить до последнего релиза.
pub async fn install(ctx: &Ctx, d: &Detected) -> anyhow::Result<InstallReport> {
    let arch = asset_arch().ok_or_else(|| anyhow!("Архитектура {} не поддерживается релизами CLIProxyAPI", std::env::consts::ARCH))?;
    let rel = fetch_release(ctx).await?;
    let version = rel.tag_name.trim_start_matches('v').to_string();
    let asset = pick_asset(&rel, asset_os(), arch).ok_or_else(|| anyhow!("В релизе {} нет архива для {}/{arch}", rel.tag_name, asset_os()))?.clone();
    let target = target_path(ctx, d)?;
    let mut report = InstallReport { version: version.clone(), path: target.clone(), previous: d.version.clone(), ..Default::default() };

    let archive = download(ctx, &asset.browser_download_url, MAX_ARCHIVE).await?;
    let sum = sha256_hex(&archive);
    match rel.assets.iter().find(|a| a.name == "checksums.txt") {
        Some(c) => {
            let text = String::from_utf8_lossy(&download(ctx, &c.browser_download_url, 1024 * 1024).await?).into_owned();
            let want = checksum_for(&text, &asset.name).ok_or_else(|| anyhow!("В checksums.txt нет {}", asset.name))?;
            if want != sum {
                bail!("Контрольная сумма {} не сходится: ждали {want}, получили {sum}", asset.name);
            }
            report.checksum = format!("SHA-256 сверена: {sum}");
        }
        None => report.notes.push("В релизе нет checksums.txt: контрольная сумма не сверена".into()),
    }

    let dir = target.parent().ok_or_else(|| anyhow!("плохой путь {}", target.display()))?.to_path_buf();
    std::fs::create_dir_all(&dir).with_context(|| format!("не создать {}", dir.display()))?;
    let staging = dir.join(format!(".staging-{version}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let arc_path = staging.join(&asset.name);
    std::fs::write(&arc_path, &archive)?;
    let result = install_staged(ctx, d, &staging, &arc_path, &target, &mut report).await;
    let _ = std::fs::remove_dir_all(&staging);
    result.map(|_| report)
}

async fn install_staged(ctx: &Ctx, d: &Detected, staging: &Path, arc_path: &Path, target: &Path, report: &mut InstallReport) -> anyhow::Result<()> {
    let out = ctx
        // -xf без z: GNU tar сам узнаёт gzip, bsdtar (macOS, Windows) — ещё и zip.
        .run(&desk_claude::command::tar_program(), &["-xf", &arc_path.to_string_lossy(), "-C", &staging.to_string_lossy(), "--no-same-owner"], Duration::from_secs(120))
        .await?;
    if !out.ok() {
        bail!("Архив не распаковался: {}", out.reason());
    }
    let new_bin = staging.join(BINARY);
    if !new_bin.is_file() {
        bail!("В архиве нет {BINARY}");
    }
    super::core::set_mode(&new_bin, 0o755)?;
    let (ver, _) = detect::probe_binary(ctx, &new_bin).await;
    if ver.is_none() {
        bail!("Скачанная программа не запускается на этой системе (нет версии в выводе -h)");
    }
    let dir = target.parent().unwrap();
    // Лицензия и пример конфига — рядом с программой.
    for f in ["LICENSE", "config.example.yaml"] {
        if staging.join(f).is_file() {
            let _ = std::fs::copy(staging.join(f), dir.join(f));
        }
    }
    let backup = target.with_file_name(format!("{BINARY}.bak"));
    let had_old = target.is_file();
    if had_old {
        std::fs::copy(target, &backup).with_context(|| format!("не сохранить копию {}", backup.display()))?;
    }
    let tmp = target.with_file_name(format!(".{BINARY}.new"));
    std::fs::copy(&new_bin, &tmp)?;
    super::core::set_mode(&tmp, 0o755)?;
    // Windows не даёт заменить файл запущенной программы, но даёт его переименовать.
    if cfg!(windows) && had_old {
        let old = target.with_file_name(format!("{BINARY}.old"));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(target, &old).with_context(|| format!("не убрать в сторону {}", target.display()))?;
    }
    std::fs::rename(&tmp, target).with_context(|| format!("не заменить {}", target.display()))?;

    let mut st = AdminState::load(ctx);
    st.binary = Some(target.to_path_buf());

    // Новая установка без конфига: свой минимальный конфиг и ключи (существующие ключи не меняются).
    if !had_old && !d.config_exists {
        let cfg = d.config.clone().unwrap_or_else(|| ctx.home.join(".cli-proxy-api/config.yaml"));
        if !cfg.exists() {
            let keys = read_keys(ctx);
            let client = keys.get(CLIENT_KEY).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| generate_key("sk-slvs-"));
            let mgmt = keys.get(MANAGEMENT_KEY).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| generate_key("mg-slvs-"));
            if let Some(p) = cfg.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::write(&cfg, y::fresh_config(8317, "~/.cli-proxy-api", &client, &mgmt))?;
            super::core::set_mode(&cfg, 0o600)?;
            write_key(ctx, CLIENT_KEY, &client)?;
            write_key(ctx, MANAGEMENT_KEY, &mgmt)?;
            st.config = Some(cfg.clone());
            report.created_config = Some(cfg);
        }
    }
    st.save(ctx)?;

    // Работал — перезапускаем; не поднялся — возвращаем прежнюю программу.
    if had_old && d.running() {
        let mut d2 = d.clone();
        d2.binary = Some(target.to_path_buf());
        match service::restart(ctx, &d2).await {
            Ok(_) => report.restarted = true,
            Err(e) => {
                std::fs::rename(&backup, target).with_context(|| format!("откат: не вернуть {}", backup.display()))?;
                let fresh = detect::detect(ctx).await;
                let back = service::restart(ctx, &fresh).await;
                bail!(
                    "Новая версия не запустилась ({e:#}). Вернул прежнюю{}",
                    match back {
                        Ok(_) => " — она снова работает".to_string(),
                        Err(e2) => format!(", но и она не поднялась: {e2:#}"),
                    }
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_and_checksums() {
        let rel: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v6.9.1",
            "assets": [
                {"name": "CLIProxyAPI_6.9.1_linux_amd64_no-plugin.tar.gz", "browser_download_url": "u1"},
                {"name": "CLIProxyAPI_6.9.1_linux_amd64.tar.gz", "browser_download_url": "u2"},
                {"name": "CLIProxyAPI_6.9.1_linux_aarch64.tar.gz", "browser_download_url": "u3"},
                {"name": "checksums.txt", "browser_download_url": "u4"},
                {"name": "CLIProxyAPI_6.9.1_darwin_aarch64.tar.gz", "browser_download_url": "u5"},
                {"name": "CLIProxyAPI_6.9.1_windows_amd64.zip", "browser_download_url": "u6"},
                {"name": "CLIProxyAPI_6.9.1_freebsd_aarch64_no-plugin.tar.gz", "browser_download_url": "u7"}
            ]
        }))
        .unwrap();
        assert_eq!(pick_asset(&rel, "linux", "amd64").unwrap().browser_download_url, "u2");
        assert_eq!(pick_asset(&rel, "linux", "aarch64").unwrap().browser_download_url, "u3");
        assert!(pick_asset(&rel, "darwin", "amd64").is_none());
        assert_eq!(pick_asset(&rel, "darwin", "aarch64").unwrap().browser_download_url, "u5");
        assert_eq!(pick_asset(&rel, "windows", "amd64").unwrap().browser_download_url, "u6");
        assert_eq!(pick_asset(&rel, "freebsd", "aarch64").unwrap().browser_download_url, "u7");
        if cfg!(target_os = "macos") {
            assert_eq!(asset_os(), "darwin");
        }
        let sums = format!("{}  CLIProxyAPI_6.9.1_linux_amd64.tar.gz\n{}  other\n", "a".repeat(64), "b".repeat(64));
        assert_eq!(checksum_for(&sums, "CLIProxyAPI_6.9.1_linux_amd64.tar.gz"), Some("a".repeat(64)));
        assert_eq!(checksum_for(&sums, "nope"), None);
        assert!(newer("6.10.0", "6.9.9") && !newer("6.9.1", "6.9.1") && newer("v7.0.0", "6.99"));
    }
}
