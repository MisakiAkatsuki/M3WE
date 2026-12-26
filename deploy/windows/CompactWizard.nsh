; The stock pages reserve space for a component description or a log.
; Use the actual dialog height so scaling follows the installer font and DPI.
!define MUI_CUSTOMFUNCTION_GUIINIT CompactWizard
!macro MoveFooter ID
  GetDlgItem $1 $HWNDPARENT ${ID}
  ${If} $1 != 0
    System::Call 'user32::GetWindowRect(p r1, p r0)'
    System::Call 'user32::MapWindowPoints(p 0, p $HWNDPARENT, p r0, i 2)'
    System::Call '*$0(i .r2, i .r3)'
    IntOp $3 $3 - $6
    System::Call 'user32::SetWindowPos(p r1, p 0, i r2, i r3, i 0, i 0, i 0x15)'
  ${EndIf}
!macroend

Function CompactWizard
  System::Store S
  System::Alloc 16
  Pop $0
  GetDlgItem $1 $HWNDPARENT 1018
  ${If} $0 != 0
  ${AndIf} $1 != 0
    System::Call 'user32::GetClientRect(p r1, p r0)'
    System::Call '*$0(i, i, i .r4, i .r5)'
    IntOp $6 $5 * ${SHORTEN_PERCENT}
    IntOp $6 $6 / 100
    IntOp $5 $5 - $6
    System::Call 'user32::SetWindowPos(p r1, p 0, i 0, i 0, i r4, i r5, i 0x16)'
    ; Back, Next, Cancel, branding and the two footer rules.
    !insertmacro MoveFooter 3
    !insertmacro MoveFooter 1
    !insertmacro MoveFooter 2
    !insertmacro MoveFooter 1028
    !insertmacro MoveFooter 1256
    !insertmacro MoveFooter 1035
    !insertmacro MoveFooter 1045
    System::Call 'user32::GetWindowRect(p $HWNDPARENT, p r0)'
    System::Call '*$0(i .r2, i .r3, i .r4, i .r5)'
    IntOp $4 $4 - $2
    IntOp $5 $5 - $3
    IntOp $5 $5 - $6
    IntOp $6 $6 / 2
    IntOp $3 $3 + $6
    System::Call 'user32::SetWindowPos(p $HWNDPARENT, p 0, i r2, i r3, i r4, i r5, i 0x14)'
  ${EndIf}
  System::Free $0
  System::Store L
FunctionEnd

; The stock inner pages retain their template size. Match the reduced
; viewport so the pane never covers the primary action or Cancel.
!macro CompactProgress
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW FitProgress
  !insertmacro MUI_PAGE_INSTFILES
  Function FitProgress
    System::Store S
    GetDlgItem $1 $HWNDPARENT 1018
    System::Alloc 16
    Pop $0
    ${If} $0 != 0
    ${AndIf} $1 != 0
      System::Call 'user32::GetClientRect(p r1, p r0)'
      System::Call '*$0(i, i, i .r4, i .r5)'
      System::Call 'user32::SetWindowPos(p $mui.InstFilesPage, p 0, i 0, i 0, i r4, i r5, i 0x16)'
    ${EndIf}
    System::Free $0
    System::Store L
  FunctionEnd
!macroend
