//! Вариант сборки: `cfg(slvs_private)`, если есть `src/private` и не задан `SLVS_PUBLIC=1` (см. `src/ext.rs`).

fn main() {
    variant();
    // Команда окна для страницы панели (её адрес — http://localhost, «удалённый» для Tauri):
    // разрешение allow-read-clipboard выдаёт capabilities/clipboard.json, allow-open-external — links.json, allow-composer
    // (нативное поле ввода, `native_composer.rs`) — composer.json; окно компаньона на рабочем столе
    // (`companion_window.rs`) — companion.json и companion-main.json.
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[
        "read_clipboard",
        "open_external",
        "composer",
        "companion_window",
        "companion_drag",
        "companion_resize",
        "companion_hit",
    ])))
        .expect("tauri-build");
}

fn variant() {
    println!("cargo::rustc-check-cfg=cfg(slvs_private)");
    println!("cargo:rerun-if-env-changed=SLVS_PUBLIC");
    let private = std::path::Path::new("src/private");
    println!("cargo:rerun-if-changed={}", if private.exists() { "src/private" } else { "src" });
    if private.exists() && std::env::var("SLVS_PUBLIC").map_or(true, |v| v != "1") {
        println!("cargo:rustc-cfg=slvs_private");
    }
}
