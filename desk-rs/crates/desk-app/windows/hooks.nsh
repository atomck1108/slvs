; Хуки установщика NSIS (Tauri 2, bundle.windows.nsis.installerHooks).
; После копирования файлов `slvs.exe --setup` ставит недостающее без окна и без прав администратора:
; Git (winget), Node.js (архив в %LOCALAPPDATA%\slvs-tools), Claude Code (claude.ai/install.ps1),
; CLIProxyAPI (релиз с GitHub, автозапуск ключом Run). Журнал — %APPDATA%\slvs\logs\setup.log.
; Если что-то не встало, установка не прерывается: панель покажет плашку «не хватает…» и кнопку.
; Голос компаньона (`slvs.exe --install-voice`) — необязательный вопрос, по умолчанию в тихой установке «нет».

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "S.L.V.S.: ставлю недостающее — Git, Node.js, Claude Code, CLIProxyAPI (несколько минут)…"
  nsExec::ExecToLog '"$INSTDIR\slvs.exe" --setup'
  Pop $0
  StrCmp $0 "0" +2 0
    DetailPrint "S.L.V.S.: не всё встало (код $0) — подробности в %APPDATA%\slvs\logs\setup.log; доставить можно в панели: Настройки → Программы"
  ; Необязательный шаг: голос компаньона (Piper и русский женский голос, ≈90 МБ). В тихой установке
  ; (/S) — «нет»; отказ или ошибка установку не прерывают, скачать можно позже в «Вид».
  MessageBox MB_YESNO|MB_ICONQUESTION "Скачать голос компаньона (Piper, русский женский голос, ≈90 МБ)?$\r$\nНеобязательно: можно и позже — Настройки → Вид → «Скачать голос»." /SD IDNO IDNO slvs_voice_skip
    DetailPrint "S.L.V.S.: скачиваю голос компаньона (Piper)…"
    nsExec::ExecToLog '"$INSTDIR\slvs.exe" --install-voice'
    Pop $0
    StrCmp $0 "0" slvs_voice_skip 0
      DetailPrint "S.L.V.S.: голос не скачался (код $0) — подробности в %APPDATA%\slvs\logs\voice-install.log; можно позже: Настройки → Вид"
  slvs_voice_skip:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Автозапуск прокси вёл к slvs.exe, которого после удаления не будет.
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SLVS CLIProxyAPI"
!macroend
