; Preserve the editor, AE workers and projects if an installation is in use.
; This hook runs before NSIS would attempt to close a running application.
!macro M3WE_REQUIRE_CLOSED
  IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 m3we_ready
  Push $0
  ; GENERIC_WRITE, share readers/writers/deleters, OPEN_EXISTING. Never write.
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\${MAINBINARYNAME}.exe", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r0'
  ${If} $0 == -1
    Pop $0
    ${If} $LANGUAGE == 1041
      MessageBox MB_ICONEXCLAMATION|MB_OK "M3WE を使用中です。作品を保存し、M3WE と連携中の After Effects を終了してから再度お試しください。" /SD IDOK
    ${Else}
      MessageBox MB_ICONEXCLAMATION|MB_OK "M3WE is in use. Save your work and close M3WE and any linked After Effects sessions before trying again." /SD IDOK
    ${EndIf}
    SetErrorLevel 32
    Abort
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r0)'
  Pop $0
  m3we_ready:
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro M3WE_REQUIRE_CLOSED
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro M3WE_REQUIRE_CLOSED
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Do not replace another editor. Re-running an update must never record
  ; this same ProgID as the previous owner of the extension.
  Push $0
  WriteRegStr SHCTX "Software\Classes\M3WE.Project" "" "M3WE Project"
  WriteRegStr SHCTX "Software\Classes\M3WE.Project\DefaultIcon" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0'
  WriteRegStr SHCTX "Software\Classes\M3WE.Project\shell\open\command" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
  WriteRegStr SHCTX "Software\Classes\.m3we\OpenWithProgids" "M3WE.Project" ""
  ReadRegStr $0 HKCR ".m3we" ""
  ${If} $0 == ""
    WriteRegStr SHCTX "Software\Classes\.m3we" "" "M3WE.Project"
  ${EndIf}
  Pop $0
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, p 0, p 0)'
  ClearErrors
  WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\App Paths\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Push $0
  ; Keep unrelated values, foreign handlers and a newer installation.
  ReadRegStr $0 SHCTX "Software\Classes\M3WE.Project\shell\open\command" ""
  ${If} $0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
    DeleteRegKey SHCTX "Software\Classes\M3WE.Project"
    DeleteRegValue SHCTX "Software\Classes\.m3we\OpenWithProgids" "M3WE.Project"
    DeleteRegKey /ifempty SHCTX "Software\Classes\.m3we\OpenWithProgids"
    ReadRegStr $0 SHCTX "Software\Classes\.m3we" ""
    ${If} $0 == "M3WE.Project"
      DeleteRegValue SHCTX "Software\Classes\.m3we" ""
    ${EndIf}
    DeleteRegKey /ifempty SHCTX "Software\Classes\.m3we"
    System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, p 0, p 0)'
  ${EndIf}
  ClearErrors
  ReadRegStr $0 SHCTX "Software\Microsoft\Windows\CurrentVersion\App Paths\${MAINBINARYNAME}.exe" ""
  ${If} $0 == "$INSTDIR\${MAINBINARYNAME}.exe"
    DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\App Paths\${MAINBINARYNAME}.exe" ""
    DeleteRegKey /ifempty SHCTX "Software\Microsoft\Windows\CurrentVersion\App Paths\${MAINBINARYNAME}.exe"
  ${EndIf}
  Pop $0
!macroend
