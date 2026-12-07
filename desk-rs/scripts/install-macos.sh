#!/usr/bin/env bash
# S.L.V.S. для macOS одной командой: ставит недостающее (Xcode Command Line Tools, Rust, Node.js,
# Claude Code), собирает приложение и ставит его в /Applications (нет прав — в ~/Applications),
# затем запускает. Ничего, кроме Command Line Tools, не требует пароля администратора: Rust — в ~/.cargo,
# Node.js — в ~/.slvs-tools/node, Claude Code — в ~/.local/bin.
#
#   bash install-macos.sh               поставить всё, собрать, установить, запустить
#   bash install-macos.sh --no-build    поставить уже собранный .app
#   bash install-macos.sh --ci          только собрать .app и .dmg (GitHub Actions), без установки
#   bash install-macos.sh --voice       то же + скачать локальный голос компаньона (Piper: piper-tts
#                                       в venv на python3 из Command Line Tools и русский женский
#                                       голос, ≈90 МБ; необязательно — можно и позже кнопкой
#                                       «Скачать голос» в Настройки → Вид)
#
# Из git-клона в конце пишет install.json (клон, ветка, коммит) — по нему приложение само находит
# новые коммиты и обновляется кнопкой. Строки «##SLVS-STAGE i/n этап время» — метки этапов для
# полосы хода обновления в приложении.
set -euo pipefail

stage() { echo "##SLVS-STAGE $1/6 $2 $(date +%s)"; }
say() { printf '\n== %s\n' "$*"; }

if [ "$(uname -s)" != Darwin ]; then
  echo "Этот скрипт — для macOS. На Linux: desk-rs/scripts/install-linux.sh" >&2
  exit 2
fi

# Корень исходников: скрипт лежит в desk-rs/scripts или (в архиве) рядом с папкой desk-rs.
here="$(cd "$(dirname "$0")" && pwd)"
if [ -d "$here/desk-rs" ]; then root="$here"; else root="$(cd "$here/../.." && pwd)"; fi
desk="$root/workspaCE"
rs="$root/desk-rs"
[ -d "$desk" ] && [ -d "$rs" ] || { echo "Не нашла папки workspaCE и desk-rs рядом со скриптом ($root)" >&2; exit 1; }

build=1
ci=0
voice=0
for arg in "$@"; do
  case "$arg" in
    --no-build) build=0 ;;
    --ci) ci=1 ;;
    --voice) voice=1 ;;
    *) echo "Неизвестный ключ: $arg" >&2; exit 2 ;;
  esac
done

arch="$(uname -m)" # arm64 (Apple Silicon) или x86_64 (Intel)

tools="$HOME/.slvs-tools"
export PATH="$HOME/.cargo/bin:$tools/node/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

# ---------- 1. Инструменты ----------

need_clt() {
  xcode-select -p >/dev/null 2>&1 && /usr/bin/xcrun --find clang >/dev/null 2>&1
}

if [ "$build" = 1 ]; then
  if ! need_clt; then
    say "Ставлю Xcode Command Line Tools (компилятор и git) — нажмите «Установить» в открывшемся окне"
    xcode-select --install >/dev/null 2>&1 || true
    until need_clt; do sleep 10; done
    echo "Command Line Tools готовы"
  fi

  if ! command -v cargo >/dev/null 2>&1; then
    say "Ставлю Rust (rustup, в ~/.cargo)"
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  elif command -v rustup >/dev/null 2>&1; then
    rustup toolchain list | grep -q stable || rustup toolchain install stable --profile minimal
  fi
  echo "Rust: $(rustc --version)"

  node_major() { node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0; }
  if ! command -v node >/dev/null 2>&1 || [ "$(node_major)" -lt 22 ]; then
    say "Ставлю Node.js 24 (в ~/.slvs-tools/node)"
    case "$arch" in arm64) narch=darwin-arm64 ;; *) narch=darwin-x64 ;; esac
    base="https://nodejs.org/dist/latest-v24.x"
    file="$(curl -fsSL "$base/SHASUMS256.txt" | awk '{print $2}' | grep -E "^node-v[0-9.]+-$narch\.tar\.gz$" | head -1)"
    [ -n "$file" ] || { echo "Не нашла Node.js для $narch на nodejs.org" >&2; exit 1; }
    tmp="$(mktemp -d)"
    curl -fsSL "$base/$file" -o "$tmp/$file"
    (cd "$tmp" && curl -fsSL "$base/SHASUMS256.txt" | grep " $file\$" | shasum -a 256 -c -)
    rm -rf "$tools/node" && mkdir -p "$tools/node"
    tar -xzf "$tmp/$file" -C "$tools/node" --strip-components 1
    rm -rf "$tmp"
  fi
  echo "Node.js: $(node --version)"
fi

yarn_() {
  if command -v yarn >/dev/null 2>&1; then yarn "$@"; else npx --yes yarn@1.22.22 "$@"; fi
}

if [ "$ci" = 0 ] && ! command -v claude >/dev/null 2>&1; then
  say "Ставлю Claude Code (в ~/.local/bin)"
  curl -fsSL https://claude.ai/install.sh | bash || echo "Claude Code не поставился — поставьте позже: curl -fsSL https://claude.ai/install.sh | bash"
fi

# Из архива (не git-клон): исходники — в ~/slvs, там же git-репозиторий. S.L.V.S. — проект своей же
# панели (задачи доски идут в ветках этого репозитория), а новый архив поверх обновляет исходники
# следующим коммитом. Свои незакоммиченные правки в ~/slvs при этом перезаписываются файлами архива.
# Подключённый origin (свой репозиторий человека, см. update.rs) сохраняется: git init не повторяется,
# история и адрес не трогаются.
if [ "$ci" = 0 ] && ! git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  src="$HOME/slvs"
  if [ "$root" != "$src" ]; then
    say "Исходники — в ~/slvs"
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

# ---------- 2. Сборка ----------

target_dir="${CARGO_TARGET_DIR:-$rs/target}"
if [ "$build" = 1 ]; then
  stage 2 yarn
  say "Интерфейс: зависимости"
  (cd "$desk" && yarn_ install --frozen-lockfile --network-timeout 600000)
  stage 3 web
  say "Интерфейс: сборка"
  (cd "$desk" && yarn_ build)
  stage 4 cargo
  bundles=app
  [ "$ci" = 1 ] && bundles=app,dmg
  say "Приложение (Rust, release) — первая сборка идёт 10–20 минут"
  if cargo tauri --version >/dev/null 2>&1; then
    (cd "$rs/crates/desk-app" && cargo tauri build --features embed-web --bundles "$bundles")
  else
    (cd "$rs/crates/desk-app" && npx --yes @tauri-apps/cli@2 build --features embed-web --bundles "$bundles")
  fi
fi

app="$(ls -dt "$target_dir"/release/bundle/macos/*.app 2>/dev/null | head -1 || true)"
if [ -z "$app" ]; then
  echo "Нет собранного .app в $target_dir/release/bundle/macos — запустите без --no-build" >&2
  exit 1
fi
# Подпись ad-hoc: на Apple Silicon неподписанное приложение не запускается.
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || true

if [ "$ci" = 1 ]; then
  echo "Собрано: $app"
  ls "$target_dir"/release/bundle/dmg/*.dmg 2>/dev/null || true
  exit 0
fi

# ---------- 3. Установка ----------

stage 5 install
name="$(basename "$app")"
apps=/Applications
[ -w "$apps" ] || { apps="$HOME/Applications"; mkdir -p "$apps"; }
dest="$apps/$name"

# Запущенная копия держит порт 4317 — закрываем: сначала снимок для продолжения работы, потом SIGTERM.
running="$name/Contents/MacOS/slvs"
stage 6 restart
if pgrep -f "$running" >/dev/null; then
  say "Закрываю запущенную копию"
  curl -fsS -m 5 -X POST "http://127.0.0.1:${DESK_PORT:-4317}/api/update/prepare-restart" >/dev/null 2>&1 || true
  pkill -TERM -f "$running" || true
  for _ in $(seq 1 20); do pgrep -f "$running" >/dev/null || break; sleep 0.5; done
  pkill -KILL -f "$running" 2>/dev/null || true
fi

rm -rf "$dest"
ditto "$app" "$dest"
xattr -dr com.apple.quarantine "$dest" 2>/dev/null || true

# Откуда поставлено: приложение сверяет коммит с origin и предлагает обновиться.
data="${DESK_DATA_DIR:-$HOME/Library/Application Support/slvs}"
json_str() { local s=${1//\\/\\\\}; s=${s//\"/\\\"}; printf '"%s"' "$s"; }
if commit="$(git -C "$root" rev-parse HEAD 2>/dev/null)"; then
  branch="$(git -C "$root" symbolic-ref --short -q HEAD || echo "")"
  mkdir -p "$data"
  printf '{\n  "repo": %s,\n  "branch": %s,\n  "commit": %s,\n  "time": %s\n}\n' \
    "$(json_str "$root")" "$(json_str "$branch")" "$(json_str "$commit")" "$(json_str "$(date -u +%Y-%m-%dT%H:%M:%SZ)")" \
    > "$data/install.json"
fi

# Необязательный шаг: голос компаньона (Piper). Не встал — установка не прерывается.
if [ "$voice" = 1 ]; then
  say "Голос компаньона (Piper, ≈90 МБ)"
  "$dest/Contents/MacOS/slvs" --install-voice || echo "Внимание: голос не скачался (подробности — $data/logs/voice-install.log); можно позже: Настройки → Вид → «Скачать голос»"
fi

echo
echo "Установлено: $dest"
open "$dest"
echo "Запущено. Дальше S.L.V.S. — в Launchpad и в папке «Программы»."
command -v claude >/dev/null 2>&1 && ! [ -f "$HOME/.claude.json" ] && \
  echo "Войдите в Claude Code один раз: откройте Терминал, наберите claude и следуйте подсказкам."
exit 0
