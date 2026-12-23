; Minimal NSIS installer for ENVI
; Build with:
;   makensis /DBG_IMAGE="path\to\bg.bmp" installer\envi.nsi
; Or simply place a BMP file at installer\bg.bmp and run:
;   makensis installer\envi.nsi

!include "MUI2.nsh"

!define APP_NAME "ENVI"
!define APP_VERSION "0.1.0"
!define APP_EXE "envi.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

!ifndef ROOT_DIR
  !define ROOT_DIR ".."
!endif

!ifndef OUT_FILE
  !define OUT_FILE "${ROOT_DIR}\dist\ENVI-${APP_VERSION}-setup.exe"
!endif

!ifndef BG_IMAGE
  !if /FileExists "${__FILEDIR__}\bg.bmp"
    !define BG_IMAGE "${__FILEDIR__}\bg.bmp"
  !endif
!endif

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

; As few clicks as possible: single Install button, then auto-close
AutoCloseWindow true
ShowInstDetails nevershow
ShowUninstDetails nevershow

; Optional custom background image via NSIS built-in BgImage plugin
!ifdef BG_IMAGE
  !define HAVE_BG_IMAGE
!endif

!ifdef HAVE_BG_IMAGE
Function .onGUIInit
  InitPluginsDir
  File "/oname=$PLUGINSDIR\bg.bmp" "${BG_IMAGE}"
  BgImage::SetBg /NOUNLOAD /FILLSCREEN "$PLUGINSDIR\bg.bmp"
  BgImage::Redraw /NOUNLOAD
FunctionEnd

Function .onGUIEnd
  BgImage::Destroy
FunctionEnd
!endif

; Single page with "Install" button (1 click total)
!define MUI_DIRECTORYPAGE_TEXT_TOP "Click Install to set up ${APP_NAME}. It will close automatically when finished."
!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "Done"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetOutPath "$INSTDIR"
  File "${ROOT_DIR}\target\release\${APP_EXE}"
  File "${ROOT_DIR}\README.md"
  File "${ROOT_DIR}\THIRD_PARTY_NOTICES.md"

  SetOutPath "$INSTDIR\data"
  File "${ROOT_DIR}\data\dict.envi"

  SetOutPath "$INSTDIR\models"
  File "${ROOT_DIR}\models\ppocrv6_tiny_det_fp16.mnn"
  File "${ROOT_DIR}\models\ppocrv6_small_rec_fp16.mnn"
  File "${ROOT_DIR}\models\ppocrv6_small_keys.txt"

!if /FileExists "${ROOT_DIR}\dist\envi-lookup\licenses\APACHE-2.0-PaddleOCR.txt"
  SetOutPath "$INSTDIR\licenses"
  File "${ROOT_DIR}\dist\envi-lookup\licenses\APACHE-2.0-PaddleOCR.txt"
!endif

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Start Menu shortcut
  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"

  ; Per-user Add/Remove Programs entry
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ; Launch app after install, then window auto-closes
  Exec '"$INSTDIR\${APP_EXE}"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\data"
  RMDir /r "$INSTDIR\models"
  RMDir /r "$INSTDIR\licenses"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "ENVI Lookup"
SectionEnd
