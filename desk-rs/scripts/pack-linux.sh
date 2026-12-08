#!/usr/bin/env bash
# Архив исходников S.L.V.S. для установки на Linux: распаковать и запустить одну команду.
# Берётся закоммиченная ветка (по умолчанию текущий коммит; SLVS_REF=<ветка или коммит>):
# только desk-rs и workspaCE, без памяти харнеса и прочих файлов репозитория.
# Сборка для передачи — без данных владельца: конфиг workspaCE/desk.config.json заменяется
# нейтральным (clean.config.json), стендовые скрипты desk-rs/bench не кладутся, а перед упаковкой
# private_check.py ищет в дереве признаки этой машины (логин, проекты, Redmine, пути) и файлы
# 3D-моделей (.glb/.fbx/.pmx и расширения сборки владельца) — нашлось, значит архива нет.
#
#   desk-rs/scripts/pack-linux.sh [папка]   → <папка>/slvs-linux-<коммит>.tar.gz (по умолчанию /tmp)
#
# install-linux.sh из архива кладёт исходники в ~/slvs и заводит там свой отдельный git-репозиторий
# (с этим клоном не связан): новый архив поверх ложится следующим коммитом.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
out_dir="${1:-/tmp}"
ref="${SLVS_REF:-HEAD}"

git -C "$root" rev-parse -q --verify "$ref^{commit}" >/dev/null || { echo "Нет ветки или коммита $ref" >&2; exit 1; }
commit="$(git -C "$root" rev-parse --short=10 "$ref")"
mkdir -p "$out_dir"
out="$(cd "$out_dir" && pwd)/slvs-linux-$commit.tar.gz"

if [ "$ref" = HEAD ] && ! git -C "$root" diff --quiet HEAD -- desk-rs workspaCE; then
  echo "Внимание: в desk-rs/workspaCE есть незакоммиченные правки — в архив они не попадут" >&2
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
tree="$tmp/slvs"
mkdir -p "$tree"
# В клоне со скриптами выпуска (tree.sh) — то же «голое» дерево и те же проверки, что у архивов pack.sh
# и публичного снимка: без частей сборки владельца.
tree_sh="$root/desk-rs/scripts/tree.sh"
if [ -f "$tree_sh" ]; then
  . "$tree_sh"
  slvs_tree_build "$root" "$ref" "$tree"
else
  git -C "$root" archive --format=tar "$ref" desk-rs workspaCE | tar -x -C "$tree"
  # Стенды, исходники tap Homebrew/Scoop и документация разработчика (адрес tap — аккаунт автора) в архив
  # не кладутся — как в pack.sh.
  rm -rf "$tree/desk-rs/bench" "$tree/desk-rs/packaging" "$tree/desk-rs/README.md" "$tree/workspaCE/README.md"
  git -C "$root" show "$ref:desk-rs/crates/desk-server/clean.config.json" > "$tree/workspaCE/desk.config.json"
  rm -f "$tree/workspaCE/desk.config.local.json"
fi
# Версия из тегов (в архиве нет .git): desk-rs/VERSION и номер в tauri.conf.json (version.sh --stamp).
bash "$root/desk-rs/scripts/version.sh" --stamp "$tree" "$ref"

cat > "$tree/УСТАНОВКА.md" <<'EOF'
# S.L.V.S. для Linux

Нужны: git, curl, rsync, Node.js 20+ и yarn, Rust (rustup), зависимости Tauri
(webkit2gtk-4.1, libayatana-appindicator3 или libappindicator-gtk3, librsvg).

```bash
tar -xzf slvs-linux-*.tar.gz
cd slvs && ./install.sh
```

Скрипт переносит исходники в `~/slvs` и заводит там отдельный git-репозиторий, собирает
приложение и ставит его в `~/Applications/SLVS.AppImage` с ярлыком в меню приложений.
Новый архив ставится так же: распаковать и запустить `./install.sh`, история в `~/slvs`
сохранится, а обновление ляжет туда следующим коммитом.
EOF
printf '#!/usr/bin/env bash\nexec "$(dirname "$(readlink -f "$0")")/desk-rs/scripts/install-linux.sh" "$@"\n' > "$tree/install.sh"
chmod +x "$tree/install.sh"

if [ -f "$tree_sh" ]; then
  slvs_tree_check "$root" "$ref" "$tree" || { echo "Архив не собран: проверки дерева (tree.sh)" >&2; exit 1; }
else
  python3 -I "$root/desk-rs/scripts/private_check.py" "$tree" "$root" || { echo "Архив не собран: уберите личные данные и файлы моделей" >&2; exit 1; }
fi

tar -C "$tmp" -czf "$out" slvs
echo "$out ($(du -h "$out" | cut -f1))"
