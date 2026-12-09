#!/usr/bin/env bash
# Пакет S.L.V.S. для Arch/Manjaro: .pkg.tar.zst ставится `sudo pacman -U`, без FUSE. Внутри /usr/bin/slvs
# (фронт встроен), ярлык в меню и иконки; WebKitGTK и прочие библиотеки — системные (depends в PKGBUILD).
# Собирается только публичный вариант: из снимка publish-public.sh (release.yml зеркала), где нет
# частей сборки владельца, — дерево с ними скрипт не собирает.
#
#   bash desk-rs/packaging/arch/build.sh [папка]   → <папка>/slvs-<версия>-x86_64.pkg.tar.zst и .sha256
#                                                    (по умолчанию /tmp/slvs-arch)
# Нужны (Arch): base-devel rust nodejs npm yarn webkit2gtk-4.1 gtk3 libayatana-appindicator librsvg.
# Запуск не от root (makepkg). SLVS_URL — адрес репозитория для поля url пакета. SLVS_NO_BUILD=1 — не
# собирать, взять готовый $CARGO_TARGET_DIR/release/slvs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
out_dir="${1:-/tmp/slvs-arch}"
mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd)"
[ "$(id -u)" != 0 ] || { echo "makepkg не работает от root: запустите от обычного пользователя" >&2; exit 1; }
private="$(find "$root/desk-rs" "$root/workspaCE" -path '*/node_modules' -prune -o -path '*/target' -prune \
  -o -type d -name private -print | head -1)"
[ -z "$private" ] || { echo "В дереве части сборки владельца ($private): пакет собирается только из снимка" >&2; exit 1; }

version="$(cat "$root/desk-rs/VERSION")"
target_dir="${CARGO_TARGET_DIR:-$root/desk-rs/target}"
export CARGO_TARGET_DIR="$target_dir" SLVS_PUBLIC=1

if [ "${SLVS_NO_BUILD:-0}" != 1 ]; then
  echo "== Фронт (workspaCE/web)"
  (cd "$root/workspaCE" && yarn install --frozen-lockfile && yarn build)
  echo "== Бинарник (Tauri, release, без бандла)"
  if cargo tauri --version >/dev/null 2>&1; then
    (cd "$root/desk-rs/crates/desk-app" && cargo tauri build --features embed-web --no-bundle)
  else
    (cd "$root/desk-rs/crates/desk-app" && npx --yes @tauri-apps/cli@2 build --features embed-web --no-bundle)
  fi
fi
bin="$target_dir/release/slvs"
[ -x "$bin" ] || { echo "Нет собранного $bin" >&2; exit 1; }

echo "== Пакет (makepkg)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
icons="$root/desk-rs/crates/desk-app/icons"
mkdir -p "$stage/icons"
cp "$here/PKGBUILD" "$here/slvs.desktop" "$stage/"
cp "$bin" "$stage/slvs"
cp "$icons"/{32x32,48x48,64x64,128x128,256x256}.png "$icons/icon.png" "$stage/icons/"
cp "$root/workspaCE/build/icon.svg" "$stage/icons/icon.svg"
# В pkgver нельзя «-»: метка пред-версии (0.5.0-test) идёт через «_».
sed -i "s|^pkgver=.*|pkgver=${version//-/_}|" "$stage/PKGBUILD"
if [ -n "${SLVS_URL:-}" ]; then sed -i "s|^url=.*|url='$SLVS_URL'|" "$stage/PKGBUILD"; else sed -i '/^url=/d' "$stage/PKGBUILD"; fi
(cd "$stage" && PKGDEST="$stage/out" PKGEXT=.pkg.tar.zst makepkg -f --nodeps --noconfirm)

pkgs=("$stage"/out/slvs-*.pkg.tar.zst)
[ "${#pkgs[@]}" = 1 ] && [ -f "${pkgs[0]}" ] || { echo "makepkg не дал ровно один пакет: ${pkgs[*]}" >&2; exit 1; }
name="slvs-$version-x86_64.pkg.tar.zst"
mv "${pkgs[0]}" "$out_dir/$name"
(cd "$out_dir" && sha256sum "$name" > "$name.sha256")
echo "$out_dir/$name ($(du -h "$out_dir/$name" | cut -f1)) sha256 $(cut -d' ' -f1 "$out_dir/$name.sha256")"
