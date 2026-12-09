# S.L.V.S.

Панель проектов для агентов Claude Code: доска задач, чаты, куратор. Сервер и окно — Rust (`desk-rs`),
интерфейс — React (`workspaCE`).

Этот репозиторий — снимки исходников выпусков: каждый коммит — одна версия (`S.L.V.S. X.Y.Z`), тег
`vX.Y.Z` на нём собирает выпуск.

## Установка

- **macOS (Apple Silicon)** — Homebrew: [desk-rs/MACOS.md](desk-rs/MACOS.md), раздел «Homebrew».
- **Windows (x64)** — Scoop или установщик из [Releases](../../releases): [desk-rs/WINDOWS.md](desk-rs/WINDOWS.md).
- **Manjaro / Arch Linux (x86_64)** — пакет `slvs-<версия>-x86_64.pkg.tar.zst` из [Releases](../../releases),
  без FUSE, зависимости (WebKitGTK и др.) pacman ставит сам. Пакет не подписан, поэтому сначала скачать,
  потом ставить файлом (`pacman -U <адрес>` требует подпись):

  ```bash
  curl -fLO https://github.com/<владелец>/<репозиторий>/releases/download/v<версия>/slvs-<версия>-x86_64.pkg.tar.zst
  sudo pacman -U ./slvs-<версия>-x86_64.pkg.tar.zst
  ```

  Обновление — так же с новым пакетом, удаление — `sudo pacman -R slvs`.
- **Сборка из исходников** — `bash desk-rs/scripts/install-macos.sh`, `desk-rs\scripts\install-windows.ps1`
  или `bash desk-rs/scripts/install-linux.sh` из корня клона.

## Выпуск

`.github/workflows/release.yml`: тег `vX.Y.Z` — DMG на macOS (Apple Silicon), установщик NSIS на Windows и
пакет Arch/Manjaro (`.pkg.tar.zst` и его `.sha256`, сборка в контейнере Arch), смоук установщика и пакета
(`pacman -U` в чистом контейнере Arch, запуск под Xvfb), релиз со всеми файлами здесь, затем проверка cask
(brew install) и манифеста Scoop (scoop install) из этого релиза и обновление tap `homebrew-slvs` того же
владельца.
Run workflow без тега — проверочная сборка без публикации; с тегом — перевыпуск этого тега.

Pull request здесь не принимаются: снимки выгружаются из основной разработки целиком.
