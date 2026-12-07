# homebrew-slvs

Homebrew tap и Scoop bucket для **S.L.V.S.** — панели проектов с агентами Claude Code (macOS и Windows).
Windows — в разделе [Windows (Scoop)](#windows-scoop).

Нужен Mac на **Apple Silicon** (M1 и новее), macOS 11 или новее, и [Homebrew](https://brew.sh).
Для Mac на Intel сборки через Homebrew нет — ставьте из архива исходников (`install-macos.sh`).

## Установка

```bash
brew tap @OWNER@/slvs
brew trust @OWNER@/slvs    # Homebrew 6+ ставит из стороннего tap только после доверия
brew install --cask @OWNER@/slvs/slvs
```

Приложение ляжет в «Программы» как **S.L.V.S.**. Откройте его из Launchpad или Spotlight.

S.L.V.S. работает через **Claude Code**. Если команды `claude` ещё нет:

```bash
curl -fsSL https://claude.ai/install.sh | bash
claude    # один раз войти в аккаунт
```

## Обновление

```bash
brew update
brew upgrade --cask slvs
```

Кнопка «Обновить» внутри приложения для установки через Homebrew не работает: она обновляет установку
из git-клона исходников. Новые версии приходят только через `brew upgrade`.

## Удаление

```bash
brew uninstall --cask slvs          # только приложение; данные и настройки остаются
brew uninstall --zap --cask slvs    # приложение и все данные S.L.V.S.
```

`--zap` дополнительно останавливает и убирает LaunchAgent-ы `local.slvs` (автозапуск при входе) и
`local.slvs.cliproxy` (CLIProxy), а затем удаляет:

- `~/Library/Application Support/slvs` — данные панели;
- `~/.local/share/slvs` — CLIProxy, который ставила панель;
- `~/.slvs-tools`;
- кэши и настройки `local.slvs` в `~/Library`.

Папку `~/.cli-proxy-api` (ключи и настройки CLIProxy) `--zap` не трогает: ею может пользоваться и
CLIProxy, поставленный отдельно. Если она не нужна, удалите её сами.

## Карантин и Gatekeeper

Сборка **не подписана** Apple Developer ID и не нотаризована. Поэтому после установки cask сам снимает
с приложения атрибут карантина (`xattr -dr com.apple.quarantine`), и macOS открывает его без
предупреждения. Если macOS всё же пишет, что приложение «повреждено» или «от неустановленного
разработчика», выполните:

```bash
xattr -dr com.apple.quarantine "/Applications/S.L.V.S..app"
```

## CLIProxy

Отдельно ставить CLIProxy не нужно. В приложении откройте «Настройки → CLIProxy» и нажмите «Установить»
или «Запустить»: панель скачает CLIProxy из релизов
[router-for-me/CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) под вашу архитектуру,
проверит SHA-256 и запустит его службой macOS (LaunchAgent `local.slvs.cliproxy`). Служба не
останавливается при закрытии окна и выходе из S.L.V.S., а после сбоя launchd поднимает её снова.
`brew upgrade` её не трогает. Журнал: `~/Library/Application Support/slvs/logs/cliproxy.log`.

## Windows (Scoop)

Нужна Windows 10 (1809+) или 11, x64, и [Scoop](https://scoop.sh).

```powershell
scoop bucket add slvs https://github.com/@OWNER@/homebrew-slvs
scoop install slvs
```

Scoop скачивает установщик из [Releases](https://github.com/@REPO@/releases) и запускает
его тихо: S.L.V.S. ставится в `%LOCALAPPDATA%\S.L.V.S.` с ярлыком в меню «Пуск» и сам доставляет то, чего
нет (WebView2, Git for Windows, Node.js, Claude Code, CLIProxyAPI). Это занимает несколько минут, журнал —
`%APPDATA%\slvs\logs\setup.log`. Потом один раз войдите в Claude: в терминале `claude`.

Обновление и удаление:

```powershell
scoop update
scoop update slvs
scoop uninstall slvs    # данные в %APPDATA%\slvs остаются
```

Без Scoop можно скачать `slvs-X.Y.Z-x64-setup.exe` из Releases и запустить его. Подписи у установщика
нет: SmartScreen может предупредить о неизвестном издателе («Подробнее» → «Выполнить в любом случае»).

## Как устроен tap

`Casks/slvs.rb`, `bucket/slvs.json` и этот README обновляет при выпуске версии (тег `vX.Y.Z`) workflow
публичного репозитория [@REPO@](https://github.com/@REPO@): он собирает DMG на macOS и установщик NSIS
на Windows, публикует их в [Releases](https://github.com/@REPO@/releases) того репозитория и записывает
в cask и манифест Scoop новые версию и sha256. Релизы до 0.1.5 лежат в Releases этого tap. Не правьте
файлы здесь руками: при следующем выпуске их перезапишут.
