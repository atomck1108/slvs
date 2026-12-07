//! Вариант сборки: `cfg(slvs_private)`, если есть `src/private` и не задан `SLVS_PUBLIC=1` (см. `src/ext.rs`).

fn main() {
    println!("cargo::rustc-check-cfg=cfg(slvs_private)");
    println!("cargo:rerun-if-env-changed=SLVS_PUBLIC");
    let private = std::path::Path::new("src/private");
    println!("cargo:rerun-if-changed={}", if private.exists() { "src/private" } else { "src" });
    if private.exists() && std::env::var("SLVS_PUBLIC").map_or(true, |v| v != "1") {
        println!("cargo:rustc-cfg=slvs_private");
    }
}
