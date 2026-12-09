#!/usr/bin/env bash
# Собирает и ставит S.L.V.S. (Tauri) для текущего пользователя: ~/Applications/SLVS.AppImage,
# иконки slvs.png, ярлык slvs.desktop в меню приложений. Автозапуск при входе приложение включает
# само при первом старте (переключатель — в меню значка в трее).
#
#   desk-rs/scripts/install-linux.sh            собрать фронт и AppImage, поставить
#   desk-rs/scripts/install-linux.sh --no-build поставить уже собранный AppImage
#   desk-rs/scripts/install-linux.sh --remove-electron  то же + удалить остатки Electron-сборки
#   desk-rs/scripts/install-linux.sh --rollback  вернуть прежнюю сборку (<AppImage>.prev и
#                                                install.prev.json, их оставляет каждая установка)
#
# В конце пишет DATA_DIR/install.json (клон, ветка, коммит) — по нему приложение само находит новые
# коммиты и обновляется кнопкой (README, «Обновление из программы»). Строки «##SLVS-STAGE i/n этап
# время» — метки этапов для полосы хода обновления в приложении.
set -euo pipefail

# Этапы обновления из приложения: 1 — git pull (делает приложение), дальше — этот скрипт.
stage() { echo "##SLVS-STAGE $1/6 $2 $(date +%s)"; }

root="$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)" # корень харнеса
desk="$root/workspaCE"
rs="$root/desk-rs"
build=1
remove_electron=0
rollback=0
# Ключи сборки владельца (`scripts/private/install-linux.sh`, функция slvs_install_extra).
extra=()
for arg in "$@"; do
  case "$arg" in
    --no-build) build=0 ;;
    --remove-electron) remove_electron=1 ;;
    --rollback) rollback=1; build=0 ;;
    *)
      if [ -f "$rs/scripts/private/install-linux.sh" ]; then extra+=("$arg"); else
        echo "Неизвестный ключ: $arg" >&2; exit 2
      fi ;;
  esac
done

# Из архива (не git-клон): исходники — в ~/slvs, там же git-репозиторий (S.L.V.S. — проект своей же
# панели: задачи доски идут в ветках этого репозитория). Новый архив поверх ложится следующим
# коммитом. Уже подключённый origin (свой репозиторий человека, см. update.rs) при этом сохраняется:
# git init не повторяется, история и адрес не трогаются.
if [ "$rollback" = 0 ] && ! git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  src="$HOME/slvs"
  if [ "$root" != "$src" ]; then
    echo "== Исходники — в ~/slvs"
    mkdir -p "$src"
    rsync -a --delete --exclude '/.git' --exclude '/.slvs' --exclude '/desk-rs/target' \
      --exclude '/workspaCE/node_modules' --exclude '/workspaCE/web/dist' "$root/" "$src/"
  fi
  git -C "$src" rev-parse --git-dir >/dev/null 2>&1 || git -C "$src" init -q -b main
  grep -qx '.slvs/' "$src/.git/info/exclude" 2>/dev/null || echo '.slvs/' >> "$src/.git/info/exclude"
  git -C "$src" add -A
  git -C "$src" diff --cached --quiet || \
    git -C "$src" -c user.name=S.L.V.S. -c user.email=slvs@localhost commit -qm "S.L.V.S. из архива ($(date +%F))"
  root="$src"
  desk="$root/workspaCE"
  rs="$root/desk-rs"
fi

if [ "$build" = 1 ]; then
  stage 2 yarn
  echo "== Фронт (workspaCE/web): зависимости"
  (cd "$desk" && yarn install --frozen-lockfile)
  stage 3 web
  echo "== Фронт (workspaCE/web): сборка"
  (cd "$desk" && yarn build)
  stage 4 cargo
  echo "== AppImage (Tauri, release)"
  if cargo tauri --version >/dev/null 2>&1; then
    (cd "$rs/crates/desk-app" && cargo tauri build --features embed-web)
  else
    (cd "$rs/crates/desk-app" && npx --yes @tauri-apps/cli@2 build --features embed-web)
  fi
fi

stage 5 install
apps="$HOME/Applications"
target="$apps/SLVS.AppImage"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
slvs_data="${DESK_DATA_DIR:-$config_home/slvs}"
if [ "$rollback" = 1 ]; then
  if [ ! -f "$target.prev" ] || [ ! -f "$slvs_data/install.prev.json" ]; then
    echo "Прежней сборки нет ($target.prev, $slvs_data/install.prev.json) — откатываться не на что" >&2
    exit 1
  fi
else
  target_dir="${CARGO_TARGET_DIR:-$rs/target}"
  image="$(ls -t "$target_dir"/release/bundle/appimage/*.AppImage 2>/dev/null | head -1 || true)"
  if [ -z "$image" ]; then
    echo "Нет собранного AppImage в $target_dir/release/bundle/appimage — запустите без --no-build" >&2
    exit 1
  fi
fi
icons="$data_home/icons/hicolor"
entries="$data_home/applications"
icon_src="$rs/crates/desk-app/icons"

# Запущенная копия S.L.V.S. держит порт 4317 и файл AppImage — закрываем её. Внутри AppImage
# бинарник — …/usr/bin/slvs.
# Сравниваем только сам запускаемый файл (первое слово командной строки): иначе под шаблон попали бы
# этот скрипт, запущенный из приложения, и процессы сборки с путями вроде …/target/release/slvs в
# аргументах.
running='^([^ ]*/)?(SLVS\.AppImage|slvs)( |$)'
# Сборка владельца: прежнее имя приложения и свои шаги (`scripts/private`, в публичный архив не входит).
if [ -f "$rs/scripts/private/install-linux.sh" ]; then . "$rs/scripts/private/install-linux.sh"; fi
stage 6 restart
if pgrep -f "$running" >/dev/null; then
  echo "== Закрываю запущенную копию"
  # Сначала — снимок для продолжения работы после запуска (resume.json: ходы, очередь, фазы доски),
  # потом SIGTERM: панель закрывается как «Выход» и дописывает снимок. Ждём до 10 с, потом -KILL.
  curl -fsS -m 5 -X POST "http://127.0.0.1:${DESK_PORT:-4317}/api/update/prepare-restart" >/dev/null 2>&1 \
    && echo "Снимок для продолжения записан" || echo "Снимок не записан (панель не ответила) — она допишет его по SIGTERM"
  pkill -TERM -f "$running" || true
  for _ in $(seq 1 20); do pgrep -f "$running" >/dev/null || break; sleep 0.5; done
  if pgrep -f "$running" >/dev/null; then
    echo "Не закрылась за 10 с — закрываю принудительно"
    pkill -KILL -f "$running" || true
    sleep 0.5
  fi
fi

# Откат: прежняя и текущая сборки меняются местами (повторный откат возвращает новую).
if [ "$rollback" = 1 ]; then
  echo "== Откат: возвращаю прежнюю сборку"
  mv -f "$target" "$target.swap" 2>/dev/null || true
  mv -f "$target.prev" "$target"
  [ -f "$target.swap" ] && mv -f "$target.swap" "$target.prev"
  if [ -f "$slvs_data/install.json" ]; then mv -f "$slvs_data/install.json" "$slvs_data/install.swap.json"; fi
  mv -f "$slvs_data/install.prev.json" "$slvs_data/install.json"
  if [ -f "$slvs_data/install.swap.json" ]; then mv -f "$slvs_data/install.swap.json" "$slvs_data/install.prev.json"; fi
  echo "Возвращена сборка из $slvs_data/install.json"
  env -u WEBKIT_DISABLE_DMABUF_RENDERER -u WEBKIT_DISABLE_COMPOSITING_MODE nohup "$target" >/dev/null 2>&1 &
  echo "Запущено."
  exit 0
fi

if command -v remove_legacy >/dev/null; then remove_legacy; fi

mkdir -p "$apps" "$entries"
# Прежняя сборка — для отката (`--rollback`, кнопка «Откатить» в панели).
if [ -f "$target" ]; then cp -f "$target" "$target.prev"; fi
install -m 755 "$image" "$target"

for size in 32 48 64 128 256 512; do
  src="$icon_src/${size}x${size}.png"
  [ "$size" = 512 ] && src="$icon_src/icon.png"
  mkdir -p "$icons/${size}x${size}/apps"
  install -m 644 "$src" "$icons/${size}x${size}/apps/slvs.png"
done
mkdir -p "$icons/scalable/apps"
install -m 644 "$desk/build/icon.svg" "$icons/scalable/apps/slvs.svg"

# StartupWMClass — класс окна GTK: имя бинарника внутри AppImage (mainBinaryName в tauri.conf.json).
cat > "$entries/slvs.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=S.L.V.S.
Comment=Панель проектов
Exec="$target" %U
Icon=$icons/512x512/apps/slvs.png
Terminal=false
Categories=Development;
StartupWMClass=slvs
DESKTOP
update-desktop-database "$entries" >/dev/null 2>&1 || true
gtk-update-icon-cache -q -t "$icons" >/dev/null 2>&1 || true
# KDE читает меню из своего кэша: без пересборки ярлык обновится только после перезахода.
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 --noincremental >/dev/null 2>&1 || true

# Откуда поставлено: приложение сверяет коммит с origin и предлагает обновиться. Прежний install.json —
# в install.prev.json (откат возвращает его вместе с прежней сборкой).
json_str() { local s=${1//\\/\\\\}; s=${s//\"/\\\"}; printf '"%s"' "$s"; }
if commit="$(git -C "$root" rev-parse HEAD 2>/dev/null)"; then
  branch="$(git -C "$root" symbolic-ref --short -q HEAD || echo "")"
  mkdir -p "$slvs_data"
  if [ -f "$target.prev" ] && [ -f "$slvs_data/install.json" ]; then cp -f "$slvs_data/install.json" "$slvs_data/install.prev.json"; fi
  printf '{\n  "repo": %s,\n  "branch": %s,\n  "commit": %s,\n  "time": %s,\n  "app": %s\n}\n' \
    "$(json_str "$root")" "$(json_str "$branch")" "$(json_str "$commit")" "$(json_str "$(date -Iseconds)")" "$(json_str "$target")" \
    > "$slvs_data/install.json"
  echo "Коммит сборки: ${commit:0:10} ($branch) — записан в $slvs_data/install.json"
fi

if [ "$remove_electron" = 1 ]; then
  echo "== Удаляю остатки Electron-сборки"
  # Сборки и кэш Electron. Папку данных не трогаем: её переносит в ~/.config/slvs само приложение.
  rm -rf "$desk/release" "$desk/dist-electron" "$HOME/.cache/electron" "$HOME/.cache/electron-builder"
fi

# Необязательные шаги сборки владельца (её ключи — в extra). Не встали — установка не прерывается.
if declare -F slvs_install_extra >/dev/null; then
  slvs_install_extra ${extra[@]+"${extra[@]}"}
elif [ "${#extra[@]}" -gt 0 ]; then
  echo "Неизвестный ключ: ${extra[0]}" >&2; exit 2
fi

echo "Установлено: $target ($(du -h "$target" | cut -f1))"
echo "Ярлык: $entries/slvs.desktop — «S.L.V.S.» в меню приложений"
command -v fusermount >/dev/null || command -v fusermount3 >/dev/null || \
  echo "Внимание: для запуска AppImage нужен FUSE (Arch: sudo pacman -S fuse2)"
# Режим отрисовки новое окно решает само (ui.renderMode): унаследованный WEBKIT_DISABLE_* от прежнего окна
# считался бы «заданным вручную» и держал бы окно в медленной отрисовке.
env -u WEBKIT_DISABLE_DMABUF_RENDERER -u WEBKIT_DISABLE_COMPOSITING_MODE nohup "$target" >/dev/null 2>&1 &
echo "Запущено."
