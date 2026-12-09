S.L.V.S. @VERSION@.

**macOS (Apple Silicon)**, Homebrew:

    brew tap @OWNER@/slvs
    brew trust @OWNER@/slvs
    brew install --cask @OWNER@/slvs/slvs
    brew upgrade --cask slvs

**Windows (x64)**, Scoop:

    scoop bucket add slvs https://github.com/@OWNER@/homebrew-slvs
    scoop install slvs
    scoop update slvs

или установщик `slvs-@VERSION@-x64-setup.exe` ниже.

**Manjaro / Arch Linux (x86_64)**, пакет `slvs-@VERSION@-x86_64.pkg.tar.zst` ниже (без FUSE; WebKitGTK и
прочие зависимости pacman поставит сам):

    curl -fLO https://github.com/@REPO@/releases/download/v@VERSION@/slvs-@VERSION@-x86_64.pkg.tar.zst
    sudo pacman -U ./slvs-@VERSION@-x86_64.pkg.tar.zst

Обновление — те же две команды с новым пакетом, удаление — `sudo pacman -R slvs`.
