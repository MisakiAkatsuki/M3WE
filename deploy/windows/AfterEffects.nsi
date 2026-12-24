; Installer for ONE edition and ONE registered copy of After Effects.
; MMD includes its own worker. No installation touches MediaCore.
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
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${OWNER}"
!ifdef TRIAL
  RequestExecutionLevel user
  !define ROOT HKCU
  !define SUFFIX ".isolated"
!else
  RequestExecutionLevel admin
  !define ROOT HKLM
  !define SUFFIX ""
!endif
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
Var Host
Var Selector
Var Backup
Var ProductKey
Var Stage
Var Base

Page custom HostPage HostConfirm
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Japanese"
LangString Choose ${LANG_ENGLISH} "Choose After Effects"
LangString Choose ${LANG_JAPANESE} "After Effects の選択"
LangString Note ${LANG_ENGLISH} "Close After Effects. Run this installer again for each version."
LangString Note ${LANG_JAPANESE} "After Effects を終了してください。複数のバージョンに入れるときは、1 つずつ実行します。"
!ifdef MMD
  LangString Usage ${LANG_ENGLISH} "Open PMM files and import or export VMD files. Includes the renderer. M3WE is not required."
  LangString Usage ${LANG_JAPANESE} "PMM の読み込みと VMD の読み書きに使います。描画プログラムを含むため、M3WE 本体は不要です。"
!else
  LangString Usage ${LANG_ENGLISH} "Open M3WE projects from File > Import > M3WE Project. Requires the M3WE editor."
  LangString Usage ${LANG_JAPANESE} "「ファイル → 読み込み → M3WE Project」から作品を開けます。M3WE 本体が必要です。"
!endif
LangString Absent ${LANG_ENGLISH} "No registered After Effects installation was found (version 25 or later)."
LangString Absent ${LANG_JAPANESE} "After Effects 25 以降のインストール先が見つかりません。"
LangString Mismatch ${LANG_ENGLISH} "Another copy or a newer version already exists. Check the Plug-ins folder. No files were changed."
LangString Mismatch ${LANG_JAPANESE} "別のコピーまたは新しいバージョンがあるため、変更を中止しました。Plug-ins フォルダーをご確認ください。"
LangString Locked ${LANG_ENGLISH} "Close After Effects and check permissions and disk space, then try again."
LangString Locked ${LANG_JAPANESE} "After Effects を閉じ、空き容量と書き込み権限を確認してからもう一度お試しください。"

; The destination is always derived from Adobe's machine-wide registration.
; No /D, user registry value, or free-form path is used for elevated writes.
Function ResolveHost
  StrCpy $Base ""
  !ifdef TRIAL
    StrCpy $0 "${TRIAL}\Plug-ins"
  !else
    ReadRegStr $0 HKLM "Software\Adobe\After Effects\$Host" "PluginInstallPath"
    StrCmp $0 "" done
    IfFileExists "$0\..\AfterFX.exe" 0 done
  !endif
  IfFileExists "$0\*.*" 0 done
  GetFullPathName $Base "$0\."
  StrCpy $INSTDIR "$Base\${PRODUCT}"
  StrCpy $ProductKey "${ENTRY}.$Host${SUFFIX}"
  done:
FunctionEnd

Function .onInit
  SetRegView 64
  ${IfNot} ${RunningX64}
    Abort
  ${EndIf}
  !ifdef TRIAL
    StrCpy $Host "26.0"
    Call ResolveHost
  !else
    IfSilent 0 +3
      SetErrorLevel 87
      Abort
  !endif
FunctionEnd

Function HostPage
  !insertmacro MUI_HEADER_TEXT "$(Choose)" "$(Note)"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error failed
  ${NSD_CreateLabel} 0 2u 100% 30u "$(Usage)"
  Pop $0
  ${NSD_CreateLabel} 0 40u 100% 12u "After Effects"
  Pop $0
  ${NSD_CreateDropList} 0 55u 100% 95u ""
  Pop $Selector
  StrCpy $2 0
  StrCpy $3 ""
  next:
    !ifdef TRIAL
      IntCmp $2 0 0 finish finish
      StrCpy $Host "26.0"
    !else
      EnumRegKey $Host HKLM "Software\Adobe\After Effects" $2
      StrCmp $Host "" finish
    !endif
    IntOp $2 $2 + 1
    StrCpy $1 $Host 2
    IntCmp $1 25 0 next 0
    Call ResolveHost
    StrCmp $Base "" next
    ${NSD_CB_AddString} $Selector "$Host"
    ${VersionCompare} "$Host" "$3" $1
    StrCmp $1 1 0 next
    StrCpy $3 $Host
    Goto next
  finish:
    StrCmp $3 "" failed
    ${NSD_CB_SelectString} $Selector "$3"
    ${NSD_CreateLabel} 0 88u 100% 48u ""
    Pop $4
    ${NSD_OnChange} $Selector HostChange
    Push $Selector
    Call HostChange
    nsDialogs::Show
    Return
  failed:
    MessageBox MB_ICONEXCLAMATION "$(Absent)"
    SetErrorLevel 2
    Quit
FunctionEnd
Function HostChange
  Pop $0
  ${NSD_GetText} $Selector $Host
  Call ResolveHost
  ${NSD_SetText} $4 "$INSTDIR"
FunctionEnd
Function HostConfirm
  ${NSD_GetText} $Selector $Host
  Call ResolveHost
  StrCmp $Base "" 0 +2
  Abort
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

Section "Install"
  Call ResolveHost
  StrCmp $Base "" mismatch
  !insertmacro RefuseLink "$Base"
  !insertmacro RefuseLink "$INSTDIR"
  IfFileExists "$Base\${MAIN}" mismatch
  IfFileExists "$Base\${RENDER}" mismatch
  ${If} ${FileExists} "$INSTDIR\*.*"
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Owner"
    StrCmp $0 "${OWNER}" 0 mismatch
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Host"
    StrCmp $0 $Host 0 mismatch
    ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Version"
    ${VersionCompare} "$0" "${VERSION}" $1
    StrCmp $1 1 mismatch
    !insertmacro Each Check
  ${EndIf}
  StrCpy $Backup "$INSTDIR\(previous)"
  StrCpy $Stage "$INSTDIR\(incoming)"
  IfFileExists "$Backup\*.*" mismatch
  IfFileExists "$Stage\*.*" mismatch
  ClearErrors
  CreateDirectory "$INSTDIR"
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
  WriteINIStr "$Stage\Installed.ini" "Link" "Host" "$Host"
  WriteINIStr "$Stage\Installed.ini" "Link" "Version" "${VERSION}"
  WriteINIStr "$Stage\Installed.ini" "Link" "Display" "${LABEL}"
  WriteUninstaller "$Stage\Uninstall.exe"
  SetOutPath "$Base"
  IfErrors discard
  !insertmacro Each BackupFile
  !insertmacro Each Publish
  WriteRegStr ${ROOT} "$ProductKey" "DisplayName" "${EDITOR} for After Effects $Host"
  WriteRegStr ${ROOT} "$ProductKey" "DisplayVersion" "${LABEL}"
  WriteRegStr ${ROOT} "$ProductKey" "Publisher" "MisakiAkatsuki"
  WriteRegStr ${ROOT} "$ProductKey" "InstallLocation" "$INSTDIR"
  WriteRegStr ${ROOT} "$ProductKey" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD ${ROOT} "$ProductKey" "NoModify" 1
  WriteRegDWORD ${ROOT} "$ProductKey" "NoRepair" 1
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
      WriteRegStr ${ROOT} "$ProductKey" "DisplayVersion" "$0"
    ${Else}
      DeleteRegKey ${ROOT} "$ProductKey"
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
  !insertmacro RefuseLink "$INSTDIR"
  ReadINIStr $0 "$INSTDIR\Installed.ini" "Link" "Owner"
  StrCmp $0 "${OWNER}" 0 mismatch
  ReadINIStr $Host "$INSTDIR\Installed.ini" "Link" "Host"
  StrCmp $Host "" mismatch
  StrCpy $ProductKey "${ENTRY}.$Host${SUFFIX}"
  ReadRegStr $0 ${ROOT} "$ProductKey" "InstallLocation"
  StrCmp $0 $INSTDIR 0 mismatch
  !insertmacro Each Check
  SetOutPath "$TEMP"
  !insertmacro Each UninstallFile
  IfFileExists "$INSTDIR\${MAIN}" locked
  IfFileExists "$INSTDIR\${RENDER}" locked
  DeleteRegKey ${ROOT} "$ProductKey"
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
