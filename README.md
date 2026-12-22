# S.L.V.S.

Панель проектов для агентов Claude Code: доска задач, чаты, куратор проекта. Работает на вашем компьютере:
Linux, macOS, Windows.

Готовые сборки — в [Releases](../../releases).

## Установка

**macOS (Apple Silicon)**, Homebrew:

```bash
brew tap atomck1108/slvs
brew trust atomck1108/slvs
brew install --cask atomck1108/slvs/slvs
```

Обновление — `brew update && brew upgrade --cask slvs`.

**Windows (x64)**, Scoop:

```powershell
scoop bucket add slvs https://github.com/atomck1108/homebrew-slvs
scoop install slvs
```

Обновление — `scoop update slvs`. Без Scoop — установщик `slvs-<версия>-x64-setup.exe` из
[Releases](../../releases).

**Manjaro / Arch Linux (x86_64)** — пакет `slvs-<версия>-x86_64.pkg.tar.zst` из [Releases](../../releases).
Он не подписан, поэтому сначала скачать, потом ставить файлом:

```bash
curl -fLO https://github.com/atomck1108/slvs/releases/download/v<версия>/slvs-<версия>-x86_64.pkg.tar.zst
sudo pacman -U ./slvs-<версия>-x86_64.pkg.tar.zst
```

Обновление — так же с новым пакетом, удаление — `sudo pacman -R slvs`.

Рядом с каждым файлом лежит его `.sha256`.

## Ошибки и вопросы

Пишите в [Issues](../../issues).
