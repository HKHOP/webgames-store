; WebGames Store NSIS installer hooks.
; Registers the install directory on the user's PATH so `webgames-store`
; works from any terminal and in shortcuts, and removes it on uninstall.

!include "WinMessages.nsh"

${StrStr}
${StrRep}
${UnStrRep}

!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKCU "Environment" "Path"
  ${StrStr} $1 "$0" "$INSTDIR"
  ${If} $1 == ""
    ${If} $0 == ""
      WriteRegExpandStr HKCU "Environment" "Path" "$INSTDIR"
    ${Else}
      WriteRegExpandStr HKCU "Environment" "Path" "$0;$INSTDIR"
    ${EndIf}
    SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=2000
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Remove the command shim the app maintains in %LOCALAPPDATA%\Microsoft\WindowsApps.
  Delete "$LOCALAPPDATA\Microsoft\WindowsApps\webgames-store.cmd"

  ReadRegStr $0 HKCU "Environment" "Path"
  ${If} $0 != ""
    ${If} $0 == "$INSTDIR"
      DeleteRegValue HKCU "Environment" "Path"
      SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=2000
    ${Else}
      ${UnStrRep} $1 "$0" "$INSTDIR;" ""
      ${UnStrRep} $2 "$1" ";$INSTDIR" ""
      ${If} $2 != $0
        WriteRegExpandStr HKCU "Environment" "Path" "$2"
        SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=2000
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
