; The desktop app's Windows installer puts the `bookclerk` command on the
; user's PATH, and its uninstaller takes it off (path.ps1). PowerShell edits
; the value because NSIS cuts strings at its own maximum length, which would
; damage a long PATH.

!macro BOOKCLERK_PATH ACTION
  nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\runtime\path.ps1" ${ACTION}'
  Pop $0
  ; The app works without its command on the PATH, so go on either way.
  StrCmp $0 "0" +2
    DetailPrint "Could not change PATH for the bookclerk command ($0)"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro BOOKCLERK_PATH add
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro BOOKCLERK_PATH remove
!macroend
