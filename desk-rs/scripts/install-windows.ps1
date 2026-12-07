# S.L.V.S. для Windows из исходников: ставит недостающее для сборки (Visual Studio Build Tools, Rust,
# Node.js), собирает установщик NSIS и запускает его. Установщик сам ставит то, что нужно панели:
# WebView2, Git, Node.js, Claude Code и CLIProxyAPI с автозапуском (slvs.exe --setup).
#
#   powershell -ExecutionPolicy Bypass -File install-windows.ps1        собрать и установить
#   powershell -ExecutionPolicy Bypass -File install-windows.ps1 -Ci    только собрать установщик (GitHub Actions)
#
# Скрипт лежит в desk-rs\scripts или (в архиве pack-windows.sh) рядом с папкой desk-rs.
# Файл в UTF-8 с BOM: Windows PowerShell 5.1 без BOM читает его в кодировке системы.
param([switch]$Ci)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

function Say([string]$text) { Write-Host "`n== $text" }
function Run([string]$exe, [string[]]$argv) {
  & $exe @argv
  if ($LASTEXITCODE -ne 0) { throw "$exe $($argv -join ' '): код $LASTEXITCODE" }
}
function Refresh-Path {
  $machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
  $user = [Environment]::GetEnvironmentVariable('Path', 'User')
  $env:Path = "$env:USERPROFILE\.cargo\bin;$user;$machine;$env:Path"
}
function Has([string]$cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }

$here = $PSScriptRoot
if (Test-Path (Join-Path $here 'desk-rs')) { $root = $here } else { $root = (Resolve-Path (Join-Path $here '..\..')).Path }
$desk = Join-Path $root 'workspaCE'
$rs = Join-Path $root 'desk-rs'
if (-not (Test-Path $desk) -or -not (Test-Path $rs)) { throw "Не нашла папки workspaCE и desk-rs рядом со скриптом ($root)" }

# ---------- 1. Инструменты сборки ----------

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$msvc = $null
if (Test-Path $vswhere) {
  $msvc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $msvc) {
  if ($Ci) { throw 'Нет Visual Studio Build Tools (C++)' }
  Say 'Ставлю Visual Studio Build Tools (компилятор C++) — подтвердите запрос прав администратора'
  Run winget @('install', '--id', 'Microsoft.VisualStudio.2022.BuildTools', '-e', '--accept-package-agreements', '--accept-source-agreements',
    '--override', '--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
}

Refresh-Path
if (-not (Has 'cargo')) {
  Say 'Ставлю Rust (rustup, в %USERPROFILE%\.cargo)'
  $init = Join-Path $env:TEMP 'rustup-init.exe'
  Invoke-WebRequest 'https://win.rustup.rs/x86_64' -OutFile $init
  Run $init @('-y', '--profile', 'minimal', '--default-toolchain', 'stable')
  Refresh-Path
}
if (-not (Has 'node')) {
  Say 'Ставлю Node.js LTS (winget)'
  Run winget @('install', '--id', 'OpenJS.NodeJS.LTS', '-e', '--scope', 'user', '--accept-package-agreements', '--accept-source-agreements')
  Refresh-Path
}
# Не «Yarn»: имена в PowerShell без учёта регистра, функция перекрыла бы yarn и вызывала бы сама себя.
function Invoke-Yarn([string[]]$argv) {
  if (Has 'yarn') { Run 'yarn' $argv } else { Run 'npx' (@('--yes', 'yarn@1.22.22') + $argv) }
}

# ---------- 2. Сборка ----------

Say 'Интерфейс: зависимости'
Push-Location $desk
try {
  Invoke-Yarn @('install', '--frozen-lockfile', '--network-timeout', '600000')
  Say 'Интерфейс: сборка'
  Invoke-Yarn @('build')
} finally { Pop-Location }

Say 'Приложение (Rust, release) и установщик NSIS — первая сборка идёт 15–30 минут'
Push-Location (Join-Path $rs 'crates\desk-app')
try {
  Run 'npx' @('--yes', '@tauri-apps/cli@2', 'build', '--features', 'embed-web', '--bundles', 'nsis')
} finally { Pop-Location }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $rs 'target' }
$setup = Get-ChildItem (Join-Path $target 'release\bundle\nsis\*-setup.exe') | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) { throw "Нет установщика в $target\release\bundle\nsis" }
Write-Host "Установщик: $($setup.FullName)"
if ($Ci) { exit 0 }

# ---------- 3. Установка ----------

Say 'Запускаю установщик: он поставит S.L.V.S. и недостающее (WebView2, Git, Node.js, Claude Code, CLIProxyAPI)'
# Не -Wait: он ждёт и потомков, а запущенный мастером CLIProxyAPI работает дальше.
(Start-Process -FilePath $setup.FullName -PassThru).WaitForExit()
Write-Host "`nГотово. S.L.V.S. — в меню «Пуск». Если ещё не входили в Claude Code: откройте терминал и наберите claude."
