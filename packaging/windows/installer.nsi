; Instalador de StageDeck para Windows. Lo genera scripts/release-mac.sh con makensis.
; Instala en la carpeta del usuario (sin administrador) para que la app pueda actualizarse sola.
Unicode true
!include "MUI2.nsh"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\StageDeck"

Name "StageDeck"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\StageDeck"
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define MUI_ICON "StageDeck.ico"
!define MUI_UNICON "StageDeck.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\stagedeck.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"

Section
  SetOutPath "$INSTDIR"
  File "${BIN}/stagedeck.exe"
  File "${BIN}/stagedeck-mcp.exe"
  File "${BIN}/stagedeck-audiotest.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\StageDeck.lnk" "$INSTDIR\stagedeck.exe"
  CreateShortcut "$DESKTOP\StageDeck.lnk" "$INSTDIR\stagedeck.exe"
  WriteRegStr HKCU "${UNKEY}" "DisplayName" "StageDeck"
  WriteRegStr HKCU "${UNKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNKEY}" "DisplayIcon" "$INSTDIR\stagedeck.exe"
  WriteRegStr HKCU "${UNKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
SectionEnd

; Solo se borra lo instalado: los datos del usuario (biblioteca y canciones) no se tocan.
Section "Uninstall"
  Delete "$INSTDIR\stagedeck.exe"
  Delete "$INSTDIR\stagedeck-mcp.exe"
  Delete "$INSTDIR\stagedeck-audiotest.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\StageDeck.lnk"
  Delete "$DESKTOP\StageDeck.lnk"
  DeleteRegKey HKCU "${UNKEY}"
SectionEnd
