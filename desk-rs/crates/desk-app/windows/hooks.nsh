; Хуки установщика NSIS (Tauri 2, bundle.windows.nsis.installerHooks).
; После копирования файлов `slvs.exe --setup` ставит недостающее без окна и без прав администратора:
; Git (winget), Node.js (архив в %LOCALAPPDATA%\slvs-tools), Claude Code (claude.ai/install.ps1),
; CLIProxyAPI (релиз с GitHub, автозапуск ключом Run). Журнал — %APPDATA%\slvs\logs\setup.log.
; Если что-то не встало, установка не прерывается: панель покажет плашку «не хватает…» и кнопку.

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "S.L.V.S.: ставлю недостающее — Git, Node.js, Claude Code, CLIProxyAPI (несколько минут)…"
  nsExec::ExecToLog '"$INSTDIR\slvs.exe" --setup'
  Pop $0
  StrCmp $0 "0" +2 0
    DetailPrint "S.L.V.S.: не всё встало (код $0) — подробности в %APPDATA%\slvs\logs\setup.log; доставить можно в панели: Настройки → Программы"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Автозапуск прокси вёл к slvs.exe, которого после удаления не будет.
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SLVS CLIProxyAPI"
!macroend
