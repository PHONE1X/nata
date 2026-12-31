Unicode True
!include "MUI2.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
!define VERSION "0.3.0"
!endif
!ifndef ROOT
!define ROOT ".."
!endif
!ifndef BIN
!define BIN "..\target\release"
!endif
!ifndef OUTDIR
!define OUTDIR "dist"
!endif

Name "ДиктоКлик — голосовая диктовка"
OutFile "${OUTDIR}\DiktoClick-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\Nata"
InstallDirRegKey HKCU "Software\Nata" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show
BrandingText "DiktoClick ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1049 "ProductName" "DiktoClick"
VIAddVersionKey /LANG=1049 "FileDescription" "Установщик ДиктоКлик — голосовой диктовки для Windows"
VIAddVersionKey /LANG=1049 "CompanyName" "PHONE1X"
VIAddVersionKey /LANG=1049 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1049 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1049 "LegalCopyright" "GPL-3.0-or-later / MIT"

!define MUI_ICON "${ROOT}\assets\mic.ico"
!define MUI_UNICON "${ROOT}\assets\mic.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Установка ДиктоКлик — голосовой диктовки"
!define MUI_WELCOMEPAGE_TEXT "ДиктоКлик печатает вашу речь в активное поле ввода. Распознавание TinyASR уже включено в установщик и работает без интернета.$\r$\n$\r$\nЕсли используется предыдущая версия, закройте её через правый клик в трее → Выход. Права администратора не нужны."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\nata-windows.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Запустить ДиктоКлик сейчас"
!define MUI_FINISHPAGE_TEXT "ДиктоКлик установлен.$\r$\n$\r$\nОткройте Блокнот. Нажмите Ctrl+Alt+U, скажите фразу и нажмите ещё раз. Управление мышью доступно в разделе «Управление»."
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "English"

Section "ДиктоКлик" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "/oname=nata-windows.exe" "${BIN}\nata-windows.exe"
  File "/oname=README.md" "${ROOT}\README.md"
  File "/oname=LIVE-WIDGET-RU.md" "${ROOT}\LIVE-WIDGET-RU.md"
  File "/oname=TESTING.md" "${ROOT}\TESTING.md"
  File "/oname=LICENSE" "${ROOT}\LICENSE"
  File "/oname=LICENSE-Nata" "${ROOT}\LICENSE-Nata"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ReadRegStr $0 HKCU "Software\Nata" "InstallDir"
  ${If} $0 == $INSTDIR
    Delete "$DESKTOP\Nata.lnk"
    Delete "$SMPROGRAMS\Nata\Nata.lnk"
    Delete "$SMPROGRAMS\Nata\Удалить Nata.lnk"
    RMDir "$SMPROGRAMS\Nata"
  ${EndIf}
  CreateDirectory "$SMPROGRAMS\ДиктоКлик"
  CreateShortcut "$SMPROGRAMS\ДиктоКлик\ДиктоКлик.lnk" "$INSTDIR\nata-windows.exe"
  CreateShortcut "$SMPROGRAMS\ДиктоКлик\Удалить ДиктоКлик.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\ДиктоКлик.lnk" "$INSTDIR\nata-windows.exe"

  WriteRegStr HKCU "Software\Nata" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "DisplayName" "ДиктоКлик — голосовая диктовка"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "Publisher" "PHONE1X"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "DisplayIcon" "$INSTDIR\nata-windows.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\ДиктоКлик.lnk"
  Delete "$SMPROGRAMS\ДиктоКлик\ДиктоКлик.lnk"
  Delete "$SMPROGRAMS\ДиктоКлик\Удалить ДиктоКлик.lnk"
  RMDir "$SMPROGRAMS\ДиктоКлик"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "NataDictation"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Nata"
  DeleteRegKey HKCU "Software\Nata"
  Delete "$INSTDIR\nata-windows.exe"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LIVE-WIDGET-RU.md"
  Delete "$INSTDIR\TESTING.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\LICENSE-Nata"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Удалить также модели, настройки и сохранённые записи ДиктоКлик в %APPDATA%\Nata и %LOCALAPPDATA%\Nata?" /SD IDNO IDNO keepData
  RMDir /r "$APPDATA\Nata"
  RMDir /r "$LOCALAPPDATA\Nata"
  keepData:
SectionEnd
