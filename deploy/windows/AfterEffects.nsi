; Both editions install once into the 64-bit Adobe shared plug-in directory.
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "nsDialogs.nsh"
!include "WordFunc.nsh"
!include "x64.nsh"
!include "WinMessages.nsh"
!include "FileFunc.nsh"
!define EDITOR "${EDITION} Link"
!ifdef MMD
  !define PRODUCT "MMD Importer & Exporter"
!else
  !define PRODUCT "M3WE Importer"
!endif
!define MAIN "${PRODUCT}.aex"
!define RENDER "${EDITION} Importer - Render.aex"
!define WORKER "MMDFileHost.exe"
!define OWNER "studio.m3we.link.${EDITION}"
!ifdef TRIAL
  RequestExecutionLevel user
  !define ROOT HKCU
  !define SUFFIX ".isolated"
  !define ADOBE "${TRIAL}\Adobe"
!else
  RequestExecutionLevel admin
  !define ROOT HKLM
  !define SUFFIX ""
  !define ADOBE "$PROGRAMFILES64\Adobe"
!endif
!define SCOPE "MediaCore"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${OWNER}.${SCOPE}${SUFFIX}"
!define SHARED "${ADOBE}\Common\Plug-ins\7.0\MediaCore"
!define MUI_ICON "${SOURCE}\app\assets\M3WE.ico"
Name "${EDITOR} for After Effects"
OutFile "${OUTFILE}"
BrandingText "MisakiAkatsuki"
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "${EDITOR} for After Effects"
VIAddVersionKey FileDescription "${PRODUCT} Setup"
VIAddVersionKey FileVersion "${LABEL}"
VIAddVersionKey ProductVersion "${LABEL}"
VIAddVersionKey LegalCopyright "Copyright (c) 2026 MisakiAkatsuki"
SetCompressor /SOLID lzma
ShowInstDetails nevershow
ShowUninstDetails nevershow
ManifestDPIAware true
Var Backup
Var Stage
Var Base
Var Legacy

!define SHORTEN_PERCENT 60
!include "CompactWizard.nsh"
Page custom SharedPage
!insertmacro CompactProgress
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Japanese"
LangString Choose ${LANG_ENGLISH} "Install ${EDITOR}"
LangString Choose ${LANG_JAPANESE} "${EDITOR} のインストール"
LangString Note ${LANG_ENGLISH} "Close After Effects and Premiere Pro."
LangString Note ${LANG_JAPANESE} "After Effects と Premiere Pro を終了してください。"
LangString Place ${LANG_ENGLISH} "Installation folder (shared by all After Effects versions)"
LangString Place ${LANG_JAPANESE} "インストール先（After Effects 共通）"
LangString Conflict ${LANG_ENGLISH} "A separate copy was found. Remove it before installing the shared copy."
LangString Conflict ${LANG_JAPANESE} "個別に導入されたコピーが見つかりました。先に次の場所のプラグインを取り外してください。"
LangString Absent ${LANG_ENGLISH} "No registered After Effects installation was found (version 25 or later)."
LangString Absent ${LANG_JAPANESE} "After Effects 25 以降のインストール先が見つかりません。"
LangString Mismatch ${LANG_ENGLISH} "Another copy or a newer version already exists. Check the shared plug-in folder. No files were changed."
LangString Mismatch ${LANG_JAPANESE} "別のコピーまたは新しいバージョンがあるため、変更を中止しました。共通のインストール先をご確認ください。"
LangString Locked ${LANG_ENGLISH} "Close After Effects and check permissions and disk space, then try again."
LangString Locked ${LANG_JAPANESE} "After Effects を閉じ、空き容量と書き込み権限を確認してからもう一度お試しください。"

!macro CheckLegacy DIR
  StrCpy $Legacy "${DIR}"
  IfFileExists "$Legacy\${MAIN}" conflict
  IfFileExists "$Legacy\${RENDER}" conflict
  !ifndef MMD
    IfFileExists "$Legacy\M3WE Import.aex" conflict
    IfFileExists "$Legacy\M3WE Effect.aex" conflict
  !endif
!macroend

; Scan registered copies only to detect conflicts. Never write to a path
; supplied by a host, a registry value, command-line arguments or the user.
Function CheckHosts
  StrCpy $2 0
  StrCpy $3 0
  next:
    !ifdef TRIAL
      IntCmp $2 0 0 finish finish
      StrCpy $0 "${TRIAL}\Host\Plug-ins"
      IntOp $2 $2 + 1
    !else
      EnumRegKey $1 HKLM "Software\Adobe\After Effects" $2
      StrCmp $1 "" finish
      IntOp $2 $2 + 1
      ReadRegStr $0 HKLM "Software\Adobe\After Effects\$1" "PluginInstallPath"
      StrCmp $0 "" next
      IfFileExists "$0\..\AfterFX.exe" 0 next
    !endif
    IfFileExists "$0\*.*" 0 next
    !insertmacro CheckLegacy "$0"
    !insertmacro CheckLegacy "$0\${PRODUCT}"
    !ifndef TRIAL
      StrCpy $1 $1 2
      IntCmp $1 25 0 next 0
    !endif
    StrCpy $3 1
    Goto next
  finish:
    StrCmp $3 1 found
    MessageBox MB_ICONEXCLAMATION "$(Absent)" /SD IDOK
    SetErrorLevel 2
    Quit
  conflict:
    MessageBox MB_ICONEXCLAMATION "$(Conflict)$\r$\n$Legacy" /SD IDOK
    SetErrorLevel 80
    Quit
  found:
FunctionEnd

Function .onInit
  SetRegView 64
  ${IfNot} ${RunningX64}
    Abort
  ${EndIf}
  !ifndef TRIAL
    IfSilent 0 +3
      SetErrorLevel 87
      Abort
  !endif
  StrCpy $Base "${SHARED}"
  StrCpy $INSTDIR "$Base\${PRODUCT}"
  Call CheckHosts
FunctionEnd

Function SharedPage
  !insertmacro MUI_HEADER_TEXT "$(Choose)" "$(Note)"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error failed
  ${NSD_CreateLabel} 0 6u 100% 14u "$(Place)"
  Pop $0
  nsDialogs::CreateControl "EDIT" ${DEFAULT_STYLES}|${ES_MULTILINE}|${ES_READONLY}|${WS_TABSTOP} 0 0 22u 100% 31u "$INSTDIR"
  Pop $0
  nsDialogs::Show
  Return
  failed:
    SetErrorLevel 2
    Quit
FunctionEnd

!macro Each OP
  !insertmacro ${OP} "${MAIN}"
  !insertmacro ${OP} "${RENDER}"
  !ifdef MMD
    !insertmacro ${OP} "${WORKER}"
  !endif
  !insertmacro ${OP} "LICENSE"
  !insertmacro ${OP} "THIRD_PARTY_NOTICES.txt"
  !insertmacro ${OP} "AE-NOTICES.md"
  !insertmacro ${OP} "Guide.md"
  !insertmacro ${OP} "Installed.ini"
  !insertmacro ${OP} "Uninstall.exe"
!macroend
!macro Check NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${NAME}", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r0'
    StrCmp $0 -1 locked
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend
!macro BackupFile NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    Rename "$INSTDIR\${NAME}" "$Backup\${NAME}"
    IfErrors rollback
  ${EndIf}
!macroend
!macro Publish NAME
  Rename "$Stage\${NAME}" "$INSTDIR\${NAME}"
  IfErrors rollback
!macroend
!macro Restore NAME
  ${IfNot} ${FileExists} "$Stage\${NAME}"
    Delete "$INSTDIR\${NAME}"
  ${EndIf}
  ${If} ${FileExists} "$Backup\${NAME}"
    Rename "$Backup\${NAME}" "$INSTDIR\${NAME}"
  ${EndIf}
!macroend
!macro Discard NAME
  Delete "$Stage\${NAME}"
!macroend
!macro Retire NAME
  Delete "$Backup\${NAME}"
!macroend
!macro UninstallFile NAME
  Delete "$INSTDIR\${NAME}"
!macroend
!macro RefuseLink DIR
  System::Call 'kernel32::GetFileAttributesW(w "${DIR}") i.r0'
  ${If} $0 != -1
    IntOp $0 $0 & 0x400
    StrCmp $0 0 +2
    Goto mismatch
  ${EndIf}
!macroend

!macro GuardDestination
  !insertmacro RefuseLink "${ADOBE}"
  !insertmacro RefuseLink "${ADOBE}\Common"
  !insertmacro RefuseLink "${ADOBE}\Common\Plug-ins"
  !insertmacro RefuseLink "${ADOBE}\Common\Plug-ins\7.0"
  !insertmacro RefuseLink "${SHARED}"
  !insertmacro RefuseLink "$INSTDIR"
!macroend

Section "Install"
  Call CheckHosts
  !insertmacro GuardDestination
  IfFileExists "$Base\${MAIN}" mismatch
  IfFileExists "$Base\${RENDER}" mismatch
  ${If} ${FileExists} "$INSTDIR\*.*"
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Owner"
    StrCmp $0 "${OWNER}" 0 mismatch
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Scope"
    StrCmp $0 "${SCOPE}" 0 mismatch
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Version"
    ${VersionCompare} "$0" "${VERSION}" $1
    StrCmp $1 1 mismatch
    !insertmacro Each Check
  ${EndIf}
  StrCpy $Backup "$INSTDIR\(previous)"
  StrCpy $Stage "$INSTDIR\(incoming)"
  !insertmacro RefuseLink "$Backup"
  !insertmacro RefuseLink "$Stage"
  IfFileExists "$Backup\*.*" mismatch
  IfFileExists "$Stage\*.*" mismatch
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors locked
  CreateDirectory "$Backup"
  CreateDirectory "$Stage"
  IfErrors locked
  SetOutPath "$Stage"
  SetOverwrite on
  File "${PAYLOAD}\${MAIN}"
  File "${PAYLOAD}\${RENDER}"
  !ifdef MMD
    File "${PAYLOAD}\${WORKER}"
  !endif
  File "${SOURCE}\LICENSE"
  File "${SOURCE}\THIRD_PARTY_NOTICES.txt"
  File /oname=AE-NOTICES.md "${SOURCE}\docs\ae-notices.md"
  File /oname=Guide.md "${GUIDE}"
  WriteINIStr "$Stage\Installed.ini" "Link" "Owner" "${OWNER}"
  WriteINIStr "$Stage\Installed.ini" "Link" "Scope" "${SCOPE}"
  WriteINIStr "$Stage\Installed.ini" "Link" "Version" "${VERSION}"
  WriteINIStr "$Stage\Installed.ini" "Link" "Display" "${LABEL}"
  WriteUninstaller "$Stage\Uninstall.exe"
  SetOutPath "$Base"
  IfErrors discard
  !insertmacro Each BackupFile
  !insertmacro Each Publish
  WriteRegStr ${ROOT} "${ENTRY}" "DisplayName" "${EDITOR} for After Effects"
  WriteRegStr ${ROOT} "${ENTRY}" "DisplayVersion" "${LABEL}"
  WriteRegStr ${ROOT} "${ENTRY}" "Publisher" "MisakiAkatsuki"
  WriteRegStr ${ROOT} "${ENTRY}" "InstallLocation" "$INSTDIR"
  WriteRegStr ${ROOT} "${ENTRY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD ${ROOT} "${ENTRY}" "NoModify" 1
  WriteRegDWORD ${ROOT} "${ENTRY}" "NoRepair" 1
  IfErrors rollback
  ReadRegDWORD $1 ${ROOT} "${ENTRY}" "InstallCount"
  ClearErrors
  IntOp $1 $1 + 1
  WriteRegDWORD ${ROOT} "${ENTRY}" "InstallCount" $1
  IfErrors rollback
  !insertmacro Each Retire
  RMDir "$Backup"
  RMDir "$Stage"
  SetErrorLevel 0
  Goto done
  rollback:
    !insertmacro Each Restore
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Display"
    ${If} $0 != ""
      WriteRegStr ${ROOT} "${ENTRY}" "DisplayVersion" "$0"
    ${Else}
      DeleteRegKey ${ROOT} "${ENTRY}"
    ${EndIf}
  discard:
    !insertmacro Each Discard
    RMDir "$Stage"
    RMDir "$Backup"
    RMDir "$INSTDIR"
  locked:
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(Locked)" /SD IDOK
    SetErrorLevel 32
    Abort
  mismatch:
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(Mismatch)" /SD IDOK
    SetErrorLevel 80
    Abort
  done:
SectionEnd

Section "Uninstall"
  SetRegView 64
  StrCmp $INSTDIR "${SHARED}\${PRODUCT}" 0 mismatch
  !insertmacro GuardDestination
  ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Owner"
  StrCmp $0 "${OWNER}" 0 mismatch
  ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Scope"
  StrCmp $0 "${SCOPE}" 0 mismatch
  ReadRegStr $0 ${ROOT} "${ENTRY}" "InstallLocation"
  StrCmp $0 $INSTDIR 0 mismatch
  !insertmacro Each Check
  SetOutPath "$TEMP"
  ClearErrors
  !insertmacro Each UninstallFile
  IfErrors locked
  IfFileExists "$INSTDIR\${MAIN}" locked
  IfFileExists "$INSTDIR\${RENDER}" locked
  DeleteRegKey ${ROOT} "${ENTRY}"
  RMDir "$INSTDIR"
  SetErrorLevel 0
  Goto done
  locked:
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(Locked)" /SD IDOK
    SetErrorLevel 32
    Abort
  mismatch:
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(Mismatch)" /SD IDOK
    SetErrorLevel 80
    Abort
  done:
SectionEnd
