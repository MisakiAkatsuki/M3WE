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

; Each registration is private to this user. The shell hosts open the
; project stream themselves and never need a model path or the editor.
!define M3WE_ICON_ID "{EA1D4CFD-9659-4E2A-82D7-2C8838166013}"
!define M3WE_PANE_ID "{3E535A86-4FA1-473F-84C5-DC8CE3E63477}"
!define M3WE_ICON_EXT "{E357FCCD-A995-4576-B01F-234630154E96}"
!define M3WE_PANE_EXT "{8895B1C6-B41F-4C1C-A562-0D564250836F}"
!define M3WE_HANDLERS "Software\Microsoft\Windows\CurrentVersion\PreviewHandlers"

!macro M3WE_INSTALL_HANDLER ID EXT NAME
  WriteRegStr HKCU "Software\Classes\CLSID\${ID}" "" "M3WE ${NAME}"
  WriteRegStr HKCU "Software\Classes\CLSID\${ID}\InprocServer32" "" "$INSTDIR\M3WEExplorer-${VERSION}.dll"
  WriteRegStr HKCU "Software\Classes\CLSID\${ID}\InprocServer32" "ThreadingModel" "Apartment"
  ReadRegStr $0 HKCU "Software\Classes\M3WE.Project\ShellEx\${EXT}" ""
  ${If} $0 == ""
    WriteRegStr HKCU "Software\Classes\M3WE.Project\ShellEx\${EXT}" "" "${ID}"
  ${EndIf}
!macroend

!macro M3WE_REMOVE_HANDLER ID EXT
  ReadRegStr $0 HKCU "Software\Classes\CLSID\${ID}\InprocServer32" ""
  ${If} $0 == "$INSTDIR\M3WEExplorer-${VERSION}.dll"
    DeleteRegKey HKCU "Software\Classes\CLSID\${ID}"
    !if "${ID}" == "${M3WE_PANE_ID}"
      DeleteRegValue HKCU "${M3WE_HANDLERS}" "${ID}"
      DeleteRegKey /ifempty HKCU "${M3WE_HANDLERS}"
    !endif
    ReadRegStr $0 HKCU "Software\Classes\M3WE.Project\ShellEx\${EXT}" ""
    ${If} $0 == "${ID}"
      DeleteRegValue HKCU "Software\Classes\M3WE.Project\ShellEx\${EXT}" ""
      DeleteRegKey /ifempty HKCU "Software\Classes\M3WE.Project\ShellEx\${EXT}"
      DeleteRegKey /ifempty HKCU "Software\Classes\M3WE.Project\ShellEx"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Do not replace another editor. Re-running an update must never record
  ; this same ProgID as the previous owner of the extension.
  Push $0
  WriteRegStr SHCTX "Software\Classes\M3WE.Project" "" "M3WE Project"
  WriteRegStr SHCTX "Software\Classes\M3WE.Project\DefaultIcon" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0'
  WriteRegStr SHCTX "Software\Classes\M3WE.Project\shell\open\command" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
  ${If} $LANGUAGE == 1041
    WriteRegStr SHCTX "Software\Classes\M3WE.Project\shell\m3we_new" "" "別のウィンドウで開く"
  ${Else}
    WriteRegStr SHCTX "Software\Classes\M3WE.Project\shell\m3we_new" "" "Open in a new window"
  ${EndIf}
  WriteRegStr SHCTX "Software\Classes\M3WE.Project\shell\m3we_new\command" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --new-window $\"%1$\"'
  WriteRegStr SHCTX "Software\Classes\.m3we\OpenWithProgids" "M3WE.Project" ""
  IfFileExists "$INSTDIR\M3WEExplorer-${VERSION}.dll" 0 m3we_no_explorer
    SetRegView 64
    !insertmacro M3WE_INSTALL_HANDLER "${M3WE_ICON_ID}" "${M3WE_ICON_EXT}" "Thumbnail"
    !insertmacro M3WE_INSTALL_HANDLER "${M3WE_PANE_ID}" "${M3WE_PANE_EXT}" "Preview"
    WriteRegStr HKCU "Software\Classes\CLSID\${M3WE_PANE_ID}" "AppID" "{6D2B5079-2F0B-48DD-AB7F-97CEC514D30B}"
    WriteRegStr HKCU "${M3WE_HANDLERS}" "${M3WE_PANE_ID}" "M3WE Preview"
    SetRegView lastused
  m3we_no_explorer:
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
  SetRegView 64
  !insertmacro M3WE_REMOVE_HANDLER "${M3WE_ICON_ID}" "${M3WE_ICON_EXT}"
  !insertmacro M3WE_REMOVE_HANDLER "${M3WE_PANE_ID}" "${M3WE_PANE_EXT}"
  SetRegView lastused
  ; Keep unrelated values, foreign handlers and a newer installation.
  ReadRegStr $0 SHCTX "Software\Classes\M3WE.Project\shell\m3we_new\command" ""
  ${If} $0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --new-window $\"%1$\"'
    DeleteRegKey SHCTX "Software\Classes\M3WE.Project\shell\m3we_new\command"
    DeleteRegValue SHCTX "Software\Classes\M3WE.Project\shell\m3we_new" ""
    DeleteRegKey /ifempty SHCTX "Software\Classes\M3WE.Project\shell\m3we_new"
  ${EndIf}
  ReadRegStr $0 SHCTX "Software\Classes\M3WE.Project\shell\open\command" ""
  ${If} $0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
    DeleteRegKey SHCTX "Software\Classes\M3WE.Project\shell\open\command"
    DeleteRegKey /ifempty SHCTX "Software\Classes\M3WE.Project\shell\open"
    DeleteRegKey /ifempty SHCTX "Software\Classes\M3WE.Project\shell"
    DeleteRegKey SHCTX "Software\Classes\M3WE.Project\DefaultIcon"
    DeleteRegValue SHCTX "Software\Classes\M3WE.Project" ""
    DeleteRegKey /ifempty SHCTX "Software\Classes\M3WE.Project"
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
