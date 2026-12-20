; NexaCompress Windows Installer (NSIS 3.x)
Unicode true

!define APP_NAME "NexaCompress"
!define APP_VERSION "0.9.1"
!define APP_PUBLISHER "NexaCompress Authors"
!define APP_URL "https://github.com/frambudi75/NexaCompress"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NexaCompress"

!include "MUI2.nsh"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "..\target\release\NexaCompress-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\NexaCompress"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

; Modern UI configuration
!define MUI_ICON "nexacompress.ico"
!define MUI_UNICON "nexacompress.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\nxc-gui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch NexaCompress"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "NexaCompress Core (CLI, GUI, Service)" SecCore
  SectionIn RO
  SetOutPath "$INSTDIR"

  File "..\target\release\nxc.exe"
  File "..\target\release\nxc-gui.exe"
  File "..\target\release\nxc-service.exe"
  File "..\LICENSE"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME} ${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\nxc-gui.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Explorer Right-Click Menu" SecContextMenu
  ; File context menu
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress" "MUIVerb" "NexaCompress"
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress" "Icon" "$INSTDIR\nxc-gui.exe"
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress" "SubCommands" ""

  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\01_fast" "" "Compress (Fast) -> .nxc"
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\01_fast\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" fast'

  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\02_balanced" "" "Compress (Balanced) -> .nxc"
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\02_balanced\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" balanced'

  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\03_max" "" "Compress (Max) -> .nxc"
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\03_max\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" max'

  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\04_gui" "" "Open in NexaCompress..."
  WriteRegStr HKCU "Software\Classes\*\shell\NexaCompress\shell\04_gui\command" "" '"$INSTDIR\nxc-gui.exe" "%1"'

  ; Folder context menu
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress" "MUIVerb" "NexaCompress"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress" "Icon" "$INSTDIR\nxc-gui.exe"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress" "SubCommands" ""

  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\01_fast" "" "Compress (Fast) -> .nxc"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\01_fast\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" fast'

  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\02_balanced" "" "Compress (Balanced) -> .nxc"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\02_balanced\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" balanced'

  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\03_max" "" "Compress (Max) -> .nxc"
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\03_max\command" "" '"$INSTDIR\nxc-gui.exe" --bg-compress "%1" max'

  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\04_gui" "" "Open in NexaCompress..."
  WriteRegStr HKCU "Software\Classes\Directory\shell\NexaCompress\shell\04_gui\command" "" '"$INSTDIR\nxc-gui.exe" "%1"'

  ; .nxc file association
  WriteRegStr HKCU "Software\Classes\.nxc" "" "NexaCompress.Archive"
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive" "" "NexaCompress Archive"
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\shell" "" "02_gui"
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\DefaultIcon" "" "$INSTDIR\nxc-gui.exe,0"
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\shell\01_extract" "" "Extract here (NexaCompress)"
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\shell\01_extract\command" "" '"$INSTDIR\nxc-gui.exe" --bg-extract "%1"'
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\shell\02_gui" "" "Open in NexaCompress..."
  WriteRegStr HKCU "Software\Classes\NexaCompress.Archive\shell\02_gui\command" "" '"$INSTDIR\nxc-gui.exe" "%1"'
SectionEnd

Section "Desktop & Start Menu Shortcuts" SecShortcuts
  CreateShortcut "$DESKTOP\NexaCompress.lnk" "$INSTDIR\nxc-gui.exe" "" "$INSTDIR\nxc-gui.exe" 0
  CreateDirectory "$SMPROGRAMS\NexaCompress"
  CreateShortcut "$SMPROGRAMS\NexaCompress\NexaCompress.lnk" "$INSTDIR\nxc-gui.exe" "" "$INSTDIR\nxc-gui.exe" 0
  CreateShortcut "$SMPROGRAMS\NexaCompress\Uninstall NexaCompress.lnk" "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Add to User PATH" SecPath
  nsExec::ExecToLog 'powershell -NoProfile -ExecutionPolicy Bypass -Command "$$d=''$INSTDIR''; $$p=[Environment]::GetEnvironmentVariable(''Path'',''User''); if(-not(($$p -split '';'') -contains $$d)){ $$np=if($$p){"$$p;$$d"}else{$$d}; [Environment]::SetEnvironmentVariable(''Path'',$$np,''User'') }"'
SectionEnd

LangString DESC_SecCore ${LANG_ENGLISH} "Installs nxc.exe, nxc-gui.exe, and nxc-service.exe."
LangString DESC_SecContextMenu ${LANG_ENGLISH} "Adds NexaCompress cascading menu to Windows Explorer right-click and associates .nxc files."
LangString DESC_SecShortcuts ${LANG_ENGLISH} "Creates Desktop and Start Menu shortcuts."
LangString DESC_SecPath ${LANG_ENGLISH} "Adds the install directory to your User PATH so nxc can be run from any terminal."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} $(DESC_SecCore)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecContextMenu} $(DESC_SecContextMenu)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecShortcuts} $(DESC_SecShortcuts)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPath} $(DESC_SecPath)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Delete "$INSTDIR\nxc.exe"
  Delete "$INSTDIR\nxc-gui.exe"
  Delete "$INSTDIR\nxc-service.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$DESKTOP\NexaCompress.lnk"
  Delete "$SMPROGRAMS\NexaCompress\NexaCompress.lnk"
  Delete "$SMPROGRAMS\NexaCompress\Uninstall NexaCompress.lnk"
  RMDir "$SMPROGRAMS\NexaCompress"

  DeleteRegKey HKCU "Software\Classes\*\shell\NexaCompress"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\NexaCompress"
  DeleteRegKey HKCU "Software\Classes\.nxc"
  DeleteRegKey HKCU "Software\Classes\NexaCompress.Archive"
  DeleteRegKey HKCU "${UNINST_KEY}"

  nsExec::ExecToLog 'powershell -NoProfile -ExecutionPolicy Bypass -Command "$$d=''$INSTDIR''; $$p=[Environment]::GetEnvironmentVariable(''Path'',''User''); if($$p){ $$np=(($$p -split '';'') | Where-Object { $$_ -and ($$_ -ne $$d) }) -join '';''; [Environment]::SetEnvironmentVariable(''Path'',$$np,''User'') }"'
SectionEnd
