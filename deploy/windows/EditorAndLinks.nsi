Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"
!include "x64.nsh"
Name "M3WE"
OutFile "${OUTFILE}"
RequestExecutionLevel user
ManifestDPIAware true
ShowInstDetails nevershow
BrandingText "MisakiAkatsuki"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "M3WE"
VIAddVersionKey FileDescription "M3WE Setup"
VIAddVersionKey FileVersion "${LABEL}"
VIAddVersionKey ProductVersion "${LABEL}"
VIAddVersionKey LegalCopyright "Copyright (c) 2026 MisakiAkatsuki"
!define MUI_ICON "${ICON}"
!define SHORTEN_PERCENT 52
!include "CompactWizard.nsh"
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_PAGE_HEADER_TEXT "$(Components)"
!define MUI_PAGE_HEADER_SUBTEXT "$(Description)"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowChoices
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro CompactProgress
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Japanese"
LangString Components ${LANG_ENGLISH} "Choose what to install"
LangString Components ${LANG_JAPANESE} "インストールする項目"
LangString Description ${LANG_ENGLISH} "After Effects plug-ins require administrator approval."
LangString Description ${LANG_JAPANESE} "After Effects 用プラグインの追加には管理者の許可が必要です。"
LangString EditorLabel ${LANG_ENGLISH} "M3WE editor"
LangString EditorLabel ${LANG_JAPANESE} "M3WE 本体"
LangString ProjectLabel ${LANG_ENGLISH} "M3WE Link — Open .m3we files"
LangString ProjectLabel ${LANG_JAPANESE} "M3WE Link — .m3we の読み込み"
LangString MotionLabel ${LANG_ENGLISH} "MMD Link — Import PMM, import and export VMD"
LangString MotionLabel ${LANG_JAPANESE} "MMD Link — PMM の読み込み・VMD の入出力"
LangString Failure ${LANG_ENGLISH} "$9 setup stopped. Previously installed components are unchanged."
LangString Failure ${LANG_JAPANESE} "$9 のインストールを中止しました。先にインストールした項目はそのまま残ります。"

Function ShowChoices
  ; Keep the native component tree, including its checkboxes and keyboard handling.
  System::Store S
  GetDlgItem $1 $HWNDPARENT 1018
  System::Alloc 16
  Pop $0
  ${If} $0 != 0
  ${AndIf} $1 != 0
    System::Call 'user32::GetClientRect(p r1, p r0)'
    System::Call '*$0(i, i, i .r4, i .r5)'
    System::Call 'user32::SetWindowPos(p $mui.ComponentsPage, p 0, i 0, i 0, i r4, i r5, i 0x16)'
    ShowWindow $mui.ComponentsPage.Text 0
    ShowWindow $mui.ComponentsPage.InstTypesText 0
    ShowWindow $mui.ComponentsPage.ComponentsText 0
    IntOp $2 $5 / 5
    IntOp $3 $5 - $2
    IntOp $5 $3 * 9
    IntOp $5 $5 / 10
    System::Call 'user32::SetWindowPos(p $mui.ComponentsPage.Components, p 0, i 0, i 0, i r4, i r5, i 0x14)'
    System::Call 'user32::SetWindowPos(p $mui.ComponentsPage.SpaceRequired, p 0, i 0, i r3, i r4, i r2, i 0x14)'
  ${EndIf}
  System::Free $0
  System::Store L
FunctionEnd

; Keep the editor in the current user account. Only the existing Link
; installers elevate and write to the shared MediaCore directory.
Section "$(EditorLabel)"
  SectionIn RO
  SetOutPath "$PLUGINSDIR"
  StrCpy $9 "M3WE"
  File "/oname=Editor.exe" "${EDITOR}"
  ClearErrors
  ExecWait '"$PLUGINSDIR\Editor.exe"' $0
  IfErrors stopped
  StrCmp $0 0 done
  stopped:
    SetErrorLevel 1
    Abort "$(Failure)"
  done:
SectionEnd

!macro Link PRODUCT TITLE DEFAULT
!define REGISTRATION "Software\Microsoft\Windows\CurrentVersion\Uninstall\studio.m3we.link.${PRODUCT}.MediaCore"
Section ${DEFAULT} "${TITLE}" Sec${PRODUCT}
  StrCpy $9 "${PRODUCT} Link"
  File "/oname=${PRODUCT}Link.exe" "${LINKS}\${PRODUCT}Link_${LABEL}_x64-setup.exe"
  ; A previous installation must not turn a cancelled dialog into success.
  ReadRegDWORD $6 HKLM "${REGISTRATION}" "InstallCount"
  IntOp $6 $6 + 1
  ClearErrors
  ExecShellWait "runas" "$PLUGINSDIR\${PRODUCT}Link.exe"
  IfErrors stopped
  ReadRegDWORD $0 HKLM "${REGISTRATION}" "InstallCount"
  IfErrors stopped
  IntCmp $0 $6 0 stopped stopped
  ReadRegStr $1 HKLM "${REGISTRATION}" "DisplayVersion"
  StrCmp $1 "${LABEL}" done stopped
  stopped:
    SetErrorLevel 1
    Abort "$(Failure)"
  done:
SectionEnd
!undef REGISTRATION
!macroend
!insertmacro Link M3WE "$(ProjectLabel)" ""
!insertmacro Link MMD "$(MotionLabel)" "/o"

Function .onInit
  IfSilent 0 +3
    SetErrorLevel 87
    Abort
  InitPluginsDir
  SetRegView 64
  StrCpy $0 0
  next:
    EnumRegKey $1 HKLM "Software\Adobe\After Effects" $0
    StrCmp $1 "" absent
    IntOp $0 $0 + 1
    StrCpy $2 $1 2
    IntCmp $2 25 0 next 0
    ReadRegStr $3 HKLM "Software\Adobe\After Effects\$1" "PluginInstallPath"
    StrCmp $3 "" next
    IfFileExists "$3\..\AfterFX.exe" 0 next
    IfFileExists "$3\*.*" found next
  absent:
    SectionSetFlags ${SecM3WE} ${SF_RO}
    SectionSetFlags ${SecMMD} ${SF_RO}
  found:
FunctionEnd
