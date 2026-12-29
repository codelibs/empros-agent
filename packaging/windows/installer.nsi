; Setup program of empros-agent. Built by package.ps1, which defines VERSION,
; ARCH (x64 or arm64), STAGE (the files to install) and OUTFILE.
;
;   setup.exe /S /WATCH="D:\share"     unattended; /WATCH is needed without a configuration
;
; Exit code: 0 installed, 2 installed but the service did not start, otherwise not installed.

Unicode true
!include "LogicLib.nsh"
!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!define NAME "empros-agent"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"
; Stays after an uninstall: it says that this setup made the data folder.
!define MARKER_KEY "Software\CodeLibs\${NAME}"

Name "${NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${NAME}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} setup"
VIAddVersionKey "LegalCopyright" "Apache License 2.0"

Var DataDir
Var WatchDir
Var WatchField
Var Upgrade

Page custom WatchPageCreate WatchPageLeave
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!macro Fail Message
  MessageBox MB_OK|MB_ICONSTOP "${Message}" /SD IDOK
  SetErrorLevel 1
  Abort
!macroend

; Fails unless $WatchDir is an existing folder given with its drive or server.
Function CheckWatchDir
  ${GetRoot} "$WatchDir" $0
  ${If} $0 == ""
  ${OrIfNot} ${FileExists} "$WatchDir\*.*"
    MessageBox MB_OK|MB_ICONEXCLAMATION "Not a folder: $\"$WatchDir$\"$\r$\nGive an existing folder with its full path (/WATCH=... when unattended)." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
FunctionEnd

Function .onInit
  !if "${ARCH}" == "arm64"
    ${IfNot} ${IsNativeARM64}
      !insertmacro Fail "This setup is for Windows on ARM64."
    ${EndIf}
  !else
    ${IfNot} ${RunningX64}
      !insertmacro Fail "This setup needs 64-bit Windows."
    ${EndIf}
  !endif
  SetShellVarContext all
  SetRegView 64
  StrCpy $DataDir "$APPDATA\${NAME}"

  ReadRegStr $0 HKLM "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
    ; The service points at the program there.
    StrCpy $Upgrade "1"
    StrCpy $INSTDIR $0
  ${Else}
    nsExec::Exec '"$SYSDIR\sc.exe" query ${NAME}'
    Pop $0
    ${If} $0 == 0
      !insertmacro Fail "A service named ${NAME} already exists. Remove it, then run the setup again."
    ${EndIf}
  ${EndIf}

  ; The service runs as LocalSystem and obeys the configuration in this folder, and any
  ; user can create folders in ProgramData. Only trust one that this setup made.
  ReadRegStr $0 HKLM "${MARKER_KEY}" "DataDir"
  ${If} $0 == ""
  ${AndIf} ${FileExists} "$DataDir"
    !insertmacro Fail "$DataDir already exists. Move or remove it, then run the setup again."
  ${EndIf}

  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/WATCH=" $WatchDir
  ${If} ${Silent}
  ${AndIfNot} ${FileExists} "$DataDir\agent.toml"
    Call CheckWatchDir
  ${EndIf}
FunctionEnd

Function WatchPageCreate
  ; An existing configuration is kept as it is.
  ${If} ${FileExists} "$DataDir\agent.toml"
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "Watched folder" "The changes under this folder are written to list files."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 12u "Folder to watch, on this computer:"
  Pop $0
  ${NSD_CreateDirRequest} 0 14u 80% 12u "$WatchDir"
  Pop $WatchField
  ${NSD_CreateBrowseButton} 82% 13u 18% 14u "Browse..."
  Pop $0
  ${NSD_OnClick} $0 Browse
  ${NSD_CreateLabel} 0 36u 100% 36u "The configuration, the list files and the log are kept in $DataDir, which only administrators can open."
  Pop $0
  nsDialogs::Show
FunctionEnd

Function Browse
  Pop $0
  ${NSD_GetText} $WatchField $1
  nsDialogs::SelectFolderDialog "Folder to watch" "$1"
  Pop $0
  ${If} $0 != "error"
    ${NSD_SetText} $WatchField "$0"
  ${EndIf}
FunctionEnd

Function WatchPageLeave
  ${NSD_GetText} $WatchField $WatchDir
  Call CheckWatchDir
FunctionEnd

; Appends the watched folder to the configuration as UTF-8, which NSIS cannot write itself.
Function AppendWatchPath
  StrCpy $1 "path = '''$WatchDir'''$\r$\n"
  System::Call 'kernel32::WideCharToMultiByte(i 65001, i 0, w r1, i -1, p 0, i 0, p 0, p 0) i .r2'
  System::Alloc $2
  Pop $3
  System::Call 'kernel32::WideCharToMultiByte(i 65001, i 0, w r1, i -1, p r3, i r2, p 0, p 0) i .r2'
  IntOp $2 $2 - 1
  FileOpen $4 "$DataDir\agent.toml" a
  FileSeek $4 0 END
  System::Call 'kernel32::WriteFile(p r4, p r3, i r2, *i .r5, p 0) i .r6'
  FileClose $4
  System::Free $3
FunctionEnd

Section
  ${If} $Upgrade == "1"
    ; Waits until the process has ended, so that the program can be replaced.
    nsExec::Exec '"$SYSDIR\net.exe" stop ${NAME}'
    Pop $0
  ${EndIf}

  SetOutPath "$INSTDIR"
  ClearErrors
  File "${STAGE}\*.*"
  ${If} ${Errors}
    !insertmacro Fail "Cannot write to $INSTDIR."
  ${EndIf}

  ${IfNot} ${FileExists} "$DataDir"
    CreateDirectory "$DataDir"
    ; Only LocalSystem and administrators (by SID, whatever their names are).
    nsExec::ExecToLog '"$SYSDIR\icacls.exe" "$DataDir" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"'
    Pop $0
    ${If} $0 != 0
      RMDir "$DataDir"
      !insertmacro Fail "Cannot protect $DataDir."
    ${EndIf}
  ${EndIf}
  WriteRegStr HKLM "${MARKER_KEY}" "DataDir" "$DataDir"
  ; So that the account reading the list files can be given access before the first one.
  CreateDirectory "$DataDir\output"

  ${IfNot} ${FileExists} "$DataDir\agent.toml"
    File "/oname=$DataDir\agent.toml" "config.toml"
    Call AppendWatchPath
  ${EndIf}

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "CodeLibs Project"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1

  nsExec::Exec '"$SYSDIR\sc.exe" query ${NAME}'
  Pop $0
  ${If} $0 != 0
    nsExec::ExecToLog '"$INSTDIR\empros-agent.exe" service install -c "$DataDir\agent.toml"'
    Pop $0
    ${If} $0 != 0
      !insertmacro Fail "Cannot register the service. Check $DataDir\agent.toml."
    ${EndIf}
  ${EndIf}

  nsExec::ExecToLog '"$SYSDIR\net.exe" start ${NAME}'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_OK|MB_ICONEXCLAMATION "Installed, but the service did not start. See $DataDir\logs\agent.log and $DataDir\agent.toml." /SD IDOK
    SetErrorLevel 2
  ${EndIf}
SectionEnd

Function un.onInit
  SetShellVarContext all
  SetRegView 64
FunctionEnd

; The configuration, the list files and the log stay in ProgramData.
Section Uninstall
  nsExec::Exec '"$SYSDIR\net.exe" stop ${NAME}'
  Pop $0
  nsExec::ExecToLog '"$INSTDIR\empros-agent.exe" service uninstall'
  Pop $0
  Delete "$INSTDIR\empros-agent.exe"
  Delete "$INSTDIR\agent.toml"
  Delete "$INSTDIR\agent-fess.toml"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
SectionEnd
