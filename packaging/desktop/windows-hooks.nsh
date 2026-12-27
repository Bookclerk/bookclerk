; The desktop app's Windows installer puts the `bookclerk` command on the
; user's PATH, and its uninstaller takes it off (path.ps1). PowerShell edits
; the value because NSIS cuts strings at its own maximum length, which would
; damage a long PATH. It also registers the app's id for notifications.

!macro BOOKCLERK_PATH ACTION
  nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\runtime\path.ps1" ${ACTION}'
  Pop $0
  ; The app works without its command on the PATH, so go on either way.
  StrCmp $0 "0" +2
    DetailPrint "Could not change PATH for the bookclerk command ($0)"
!macroend

; Windows shows a notification under the app id (AppUserModelID) that sent it,
; and may not show one from an id it does not know. The installer sets the bundle
; identifier as the id on its shortcuts; this registers it with the app's name
; and icon as well, so alerts keep working without a shortcut (`/NS`, or one the
; user deleted). The app sends alerts under the id only when it finds this key
; (crates/bookclerk-desktop/src/alert.rs).

!macro NSIS_HOOK_POSTINSTALL
  WriteRegExpandStr HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "DisplayName" "${PRODUCTNAME}"
  WriteRegExpandStr HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "IconUri" "$INSTDIR\runtime\bookclerk.png"
  !insertmacro BOOKCLERK_PATH add
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro BOOKCLERK_PATH remove
!macroend

; Here, not before: the uninstall stops earlier when the user keeps a running app.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${BUNDLEID}"
!macroend
