; Displaxy – Installer (NSIS 3, Modern UI 2)
; Installiert nur für den aktuellen Benutzer, ohne Administratorrechte.
;
; Bauen (aus dem Ordner installer/):
;   makensis -DVERSION=0.1.1 displaxy.nsi          (nimmt ..\target\release\Displaxy.exe)
;   makensis -DVERSION=0.1.1 -DEXE=<pfad> displaxy.nsi

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
; Absolute Pfade relativ zu diesem Skript (relative Pfade verhalten sich je nach makensis-Version unterschiedlich).
!define ROOT "${__FILEDIR__}\.."
!ifndef EXE
  !define EXE "${ROOT}\target\release\Displaxy.exe"
!endif
!ifndef OUTFILE
  !define OUTFILE "${ROOT}\target\Displaxy-Setup-${VERSION}.exe"
!endif

!define APP "Displaxy"
!define MAIN_CLASS "DisplaxyMain"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${APP}"
Caption "${APP} ${VERSION} – Setup"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
BrandingText "${APP} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1031 "ProductName" "${APP}"
VIAddVersionKey /LANG=1031 "FileDescription" "${APP} Setup"
VIAddVersionKey /LANG=1031 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1031 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1031 "LegalCopyright" "MIT-Lizenz"

; ─── Oberfläche ───
!define MUI_ICON "${ROOT}\res\displaxy.ico"
!define MUI_UNICON "${ROOT}\res\displaxy.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ROOT}\res\installer-welcome.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${ROOT}\res\installer-welcome.bmp"
!define MUI_WELCOMEPAGE_TEXT "Displaxy regelt die Helligkeit aller Bildschirme über ein Symbol im Infobereich der Taskleiste.$\r$\n$\r$\nDie Installation erfolgt nur für dein Benutzerkonto und benötigt keine Administratorrechte.$\r$\n$\r$\nEine laufende Displaxy-Instanz wird für die Installation automatisch beendet."
!define MUI_FINISHPAGE_TEXT "Displaxy wurde installiert.$\r$\n$\r$\nDas Sonnen-Symbol erscheint im Infobereich der Taskleiste (ggf. unter dem Pfeil ^). Linksklick öffnet die Regler, Rechtsklick das Menü."
!define MUI_FINISHPAGE_RUN "$INSTDIR\Displaxy.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Displaxy jetzt starten"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "German"

; ─── Laufende Instanz beenden ───
; Die neue Displaxy.exe wird vorab in einen temporären Ordner entpackt und mit --exit gestartet:
; sie schließt eine laufende Instanz sauber (Einstellungen werden gespeichert) und wartet auf ihr Ende.
Function CloseRunning
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "/oname=$PLUGINSDIR\Displaxy.exe" "${EXE}"
  ExecWait '"$PLUGINSDIR\Displaxy.exe" --exit'
  Delete "$PLUGINSDIR\Displaxy.exe"
  FindWindow $0 "${MAIN_CLASS}"
  IntCmp $0 0 done
    nsExec::Exec 'taskkill /F /IM Displaxy.exe'
    Pop $0
    Sleep 500
  done:
FunctionEnd

Function un.CloseRunning
  IfFileExists "$INSTDIR\Displaxy.exe" 0 +2
    ExecWait '"$INSTDIR\Displaxy.exe" --exit'
  FindWindow $0 "${MAIN_CLASS}"
  IntCmp $0 0 done
    nsExec::Exec 'taskkill /F /IM Displaxy.exe'
    Pop $0
    Sleep 500
  done:
FunctionEnd

; ─── Komponenten ───
Section "Displaxy" SecMain
  SectionIn RO
  Call CloseRunning
  SetOutPath "$INSTDIR"
  File "/oname=Displaxy.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Eintrag unter „Apps & Features“
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\Displaxy.exe,0"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Startmenü" SecStartMenu
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\Displaxy.exe" "" "$INSTDIR\Displaxy.exe" 0
SectionEnd

Section /o "Desktop-Symbol" SecDesktop
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\Displaxy.exe" "" "$INSTDIR\Displaxy.exe" 0
SectionEnd

Section "Autostart" SecAutostart
  ; Gleiches Format wie in der App (src/win/autostart.rs), damit das Häkchen im Tray-Menü stimmt.
  WriteRegStr HKCU "${RUN_KEY}" "${APP}" '"$INSTDIR\Displaxy.exe"'
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "Das Programm selbst (eine einzelne Datei, ca. 0,5 MB)."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "Displaxy im Startmenü anzeigen."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Eine Verknüpfung auf dem Desktop anlegen."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} "Displaxy automatisch beim Anmelden starten (jederzeit im Tray-Menü änderbar)."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ─── Deinstallation ───
Section "Uninstall"
  Call un.CloseRunning
  Delete "$INSTDIR\Displaxy.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "${APP}"
  DeleteRegKey HKCU "${UNINST_KEY}"

  ; Einstellungen nur auf Nachfrage löschen (still: behalten).
  MessageBox MB_YESNO|MB_ICONQUESTION "Sollen auch die Einstellungen von Displaxy (Namen, Bereiche, Kopplungen) gelöscht werden?" /SD IDNO IDNO keep
    RMDir /r "$APPDATA\${APP}"
  keep:
SectionEnd
