//! Вариант сборки: `cfg(slvs_private)`, если есть `src/private` и не задан `SLVS_PUBLIC=1` (см. `src/ext.rs`).

fn main() {
    let private = variant();
    // Команда окна для страницы панели (её адрес — http://localhost, «удалённый» для Tauri):
    // разрешение allow-read-clipboard выдаёт capabilities/clipboard.json, allow-open-external — links.json, allow-composer
    // (нативное поле ввода, `native_composer.rs`) — composer.json. Команды сборки владельца — в `src/private/commands.txt`.
    let mut commands = vec!["read_clipboard".to_string(), "open_external".into(), "composer".into()];
    if private {
        let extra = std::path::Path::new("src/private/commands.txt");
        println!("cargo:rerun-if-changed={}", extra.display());
        commands.extend(std::fs::read_to_string(extra).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from));
    }
    // tauri-build берёт `&'static`: build.rs живёт один запуск, утечка не страшна.
    let commands: &'static [&'static str] = Vec::leak(commands.into_iter().map(|c| &*String::leak(c)).collect());
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(commands)))
        .expect("tauri-build");
}

/// `true` — сборка владельца (`cfg(slvs_private)`).
fn variant() -> bool {
    println!("cargo::rustc-check-cfg=cfg(slvs_private)");
    println!("cargo:rerun-if-env-changed=SLVS_PUBLIC");
    let private = std::path::Path::new("src/private");
    println!("cargo:rerun-if-changed={}", if private.exists() { "src/private" } else { "src" });
    let on = private.exists() && std::env::var("SLVS_PUBLIC").map_or(true, |v| v != "1");
    if on {
        println!("cargo:rustc-cfg=slvs_private");
    }
    on
}
