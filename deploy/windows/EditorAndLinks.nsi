Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"
!include "x64.nsh"
Name "M3WE"
OutFile "${OUTFILE}"
RequestExecutionLevel user
ManifestDPIAware true
BrandingText "MisakiAkatsuki"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "M3WE"
VIAddVersionKey FileDescription "M3WE Setup"
VIAddVersionKey FileVersion "${LABEL}"
VIAddVersionKey ProductVersion "${LABEL}"
VIAddVersionKey LegalCopyright "Copyright (c) 2026 MisakiAkatsuki"
!define MUI_ICON "${ICON}"
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_COMPONENTSPAGE_TEXT_TOP "$(Description)"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Japanese"
LangString Description ${LANG_ENGLISH} "Choose plug-ins for After Effects 25 or later. Each plug-in opens its own installer and requires administrator approval."
LangString Description ${LANG_JAPANESE} "After Effects 25 以降で使うプラグインを選んでください。各プラグインの導入時に管理者の許可が必要です。"
LangString EditorLabel ${LANG_ENGLISH} "M3WE editor"
LangString EditorLabel ${LANG_JAPANESE} "M3WE 本体"
LangString ProjectLabel ${LANG_ENGLISH} "M3WE Link — Open M3WE projects"
LangString ProjectLabel ${LANG_JAPANESE} "M3WE Link — M3WE 作品の読み込み"
LangString MotionLabel ${LANG_ENGLISH} "MMD Link — Import PMM and read or write VMD"
LangString MotionLabel ${LANG_JAPANESE} "MMD Link — PMM の読み込みと VMD の読み書き"
LangString Failure ${LANG_ENGLISH} "$9 setup stopped. Previously installed components are unchanged."
LangString Failure ${LANG_JAPANESE} "$9 のインストールを中止しました。先にインストールした項目はそのまま残ります。"

; Keep the editor in the current user account. Only the existing Link
; installers elevate and choose their own registered AE destination.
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
Section ${DEFAULT} "${TITLE}" Sec${PRODUCT}
  StrCpy $9 "${PRODUCT} Link"
  File "/oname=${PRODUCT}Link.exe" "${LINKS}\${PRODUCT}Link_${LABEL}_x64-setup.exe"
  ClearErrors
  ExecShellWait "runas" "$PLUGINSDIR\${PRODUCT}Link.exe"
  IfErrors stopped
  ; ExecShellWait has no return code. Check for the installed edition.
  StrCpy $0 0
  next:
    EnumRegKey $1 HKLM "Software\Adobe\After Effects" $0
    StrCmp $1 "" stopped
    IntOp $0 $0 + 1
    ReadRegStr $2 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\studio.m3we.link.${PRODUCT}.$1" "DisplayVersion"
    StrCmp $2 "${LABEL}" done next
  stopped:
    SetErrorLevel 1
    Abort "$(Failure)"
  done:
SectionEnd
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
