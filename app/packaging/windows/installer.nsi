; AirLink's Windows installer: per user (no administrator), in %LOCALAPPDATA%\Programs\AirLink.
; Built by scripts/release/build-windows.sh: makensis -DVERSION=x.y.z -DSOURCE=<unpacked zip> -DOUTFILE=...
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinVer.nsh"

!ifndef VERSION
  !error "VERSION is not set"
!endif
!ifndef SOURCE
  !error "SOURCE is not set"
!endif

Name "Konrul"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\AirLink"
InstallDirRegKey HKCU "Software\AirLink" "InstallDir"
BrandingText "Konrul ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Konrul"
VIAddVersionKey "FileDescription" "Konrul kurulumu"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Kasim"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AirLink"
!define MUI_ICON "${NSISDIR}\Contrib\Graphics\Icons\modern-install.ico"
!define MUI_UNICON "${NSISDIR}\Contrib\Graphics\Icons\modern-uninstall.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\airlink.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Konrul'u başlat"

!insertmacro MUI_PAGE_LICENSE "${SOURCE}\LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Turkish"
!insertmacro MUI_LANGUAGE "English"

; Windows 11's new right-click menu: its package is signed with AirLink's own certificate, which
; Windows trusts only once it is in the computer's Trusted People store.
LangString ShellAsk ${LANG_TURKISH} "Konrul'un Windows 11'in yeni sağ tık menüsünde görünmesi için (Konrul ile gönder, Konrul'dan yapıştır) Windows'un Konrul'un kendi imza sertifikasına güvenmesi gerekiyor.$\r$\n$\r$\nEvet derseniz sertifika bu bilgisayarın Güvenilir Kişiler deposuna eklenir; Windows bunun için bir kez yönetici izni ister. Bu sertifika yalnızca Konrul'un menü paketini kurmaya yarar, başka bir şeye güven vermez.$\r$\n$\r$\nAirLink'in sertifikasına güvenilsin mi?"
LangString ShellAsk ${LANG_ENGLISH} "For Konrul to show in Windows 11's new right-click menu (Send with Konrul, Paste from Konrul), Windows must trust Konrul's own signing certificate.$\r$\n$\r$\nIf you say yes, the certificate is added to this computer's Trusted People store; Windows asks once for administrator permission. The certificate only lets Konrul's menu package install and grants trust to nothing else.$\r$\n$\r$\nTrust Konrul's certificate?"
LangString ShellDeclined ${LANG_TURKISH} "Konrul, Windows 11'in yeni menüsünde görünmeyecek. Konrul ile gönder ve Konrul'dan yapıştır, menüde Diğer seçenekleri göster altındaki klasik menüde çalışmaya devam eder (Geliştirici Modu açıksa yeni menüde de görünür).$\r$\n$\r$\nSertifikayı sonra eklemek için kurulumu yeniden çalıştırın."
LangString ShellDeclined ${LANG_ENGLISH} "Konrul won't show in Windows 11's new menu. Send with Konrul and Paste from Konrul keep working in the classic menu, under Show more options (and in the new menu too when Developer Mode is on).$\r$\n$\r$\nTo add the certificate later, run the installer again."
LangString ShellFailed ${LANG_TURKISH} "Konrul'un sertifikası eklenemedi (yönetici izni verilmemiş olabilir). Konrul ile gönder ve Konrul'dan yapıştır, menüde Diğer seçenekleri göster altındaki klasik menüde çalışmaya devam eder.$\r$\n$\r$\nYeniden denemek için kurulumu yeniden çalıştırın."
LangString ShellFailed ${LANG_ENGLISH} "Konrul's certificate couldn't be added (administrator permission may have been refused). Send with Konrul and Paste from Konrul keep working in the classic menu, under Show more options.$\r$\n$\r$\nTo try again, run the installer again."

; Asks to trust the certificate when the signed package is there, on Windows 11, and the
; certificate isn't trusted yet. Not in a silent install (AirLink's own update): it asked before.
Function TrustShellCertificate
!ifdef CERT_THUMB
  IfSilent done
  IfFileExists "$INSTDIR\shell\airlink-shell.msix" 0 done
  ${IfNot} ${AtLeastBuild} 22000
    Goto done
  ${EndIf}
  nsExec::Exec 'powershell.exe -NoProfile -NonInteractive -Command "if (Test-Path Cert:\LocalMachine\TrustedPeople\${CERT_THUMB}) { exit 0 } else { exit 1 }"'
  Pop $0
  StrCmp $0 "0" done
  MessageBox MB_YESNO|MB_ICONQUESTION "$(ShellAsk)" IDYES trust
  MessageBox MB_OK|MB_ICONINFORMATION "$(ShellDeclined)"
  Goto done
trust:
  ExecShellWait "runas" "$SYSDIR\certutil.exe" '-addstore TrustedPeople "$INSTDIR\shell\airlink-sign.cer"' SW_HIDE
  nsExec::Exec 'powershell.exe -NoProfile -NonInteractive -Command "if (Test-Path Cert:\LocalMachine\TrustedPeople\${CERT_THUMB}) { exit 0 } else { exit 1 }"'
  Pop $0
  StrCmp $0 "0" done
  MessageBox MB_OK|MB_ICONEXCLAMATION "$(ShellFailed)"
done:
!endif
FunctionEnd

Section "Konrul"
  ; A running AirLink holds airlink.exe open: close it first (an update).
  nsExec::Exec 'taskkill /IM airlink.exe /F'
  Sleep 500
  SetOutPath "$INSTDIR"
  File "${SOURCE}\airlink.exe"
  ; (Explorer may hold the shell extension loaded: a loaded DLL can be renamed, not overwritten)
  Delete "$INSTDIR\airlink_shell.old"
  Rename "$INSTDIR\airlink_shell.dll" "$INSTDIR\airlink_shell.old"
  Delete /REBOOTOK "$INSTDIR\airlink_shell.old"
  File "${SOURCE}\airlink_shell.dll"
  File "${SOURCE}\libEGL.dll"
  File "${SOURCE}\libGLESv2.dll"
  File "${SOURCE}\LICENSE.txt"
  File "${SOURCE}\diagnose.cmd"
  SetOutPath "$INSTDIR\fonts"
  File /r "${SOURCE}\fonts\*"
  SetOutPath "$INSTDIR\licenses"
  File /r "${SOURCE}\licenses\*"
  ; Windows 11's new right-click menu: the sparse package airlink.exe registers.
  SetOutPath "$INSTDIR\shell"
  File /r "${SOURCE}\shell\*"
  SetOutPath "$INSTDIR\Assets"
  File /r "${SOURCE}\Assets\*"
  SetOutPath "$INSTDIR"
  Call TrustShellCertificate

  WriteUninstaller "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\AirLink.lnk"  ; (its name before the app was called Konrul)
  CreateShortcut "$SMPROGRAMS\Konrul.lnk" "$INSTDIR\airlink.exe"
  WriteRegStr HKCU "Software\AirLink" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Konrul"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Kasim"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\airlink.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/kasimtmc/AirLink"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ; Silent (/S): AirLink's own update ran it; the new AirLink starts in the tray again.
  IfSilent 0 +2
    Exec '"$INSTDIR\airlink.exe" --background'
SectionEnd

Section "Uninstall"
  nsExec::Exec 'taskkill /IM airlink.exe /F'
  Sleep 500
  ; Explorer's "AirLink ile gönder", the Send To shortcut and the start-at-login entry.
  nsExec::Exec '"$INSTDIR\airlink.exe" --unregister'
  Delete "$SMPROGRAMS\Konrul.lnk"
  Delete "$SMPROGRAMS\AirLink.lnk"
  RMDir /r "$INSTDIR\fonts"
  RMDir /r "$INSTDIR\licenses"
  RMDir /r "$INSTDIR\shell"
  RMDir /r "$INSTDIR\Assets"
  Delete /REBOOTOK "$INSTDIR\airlink_shell.dll"
  Delete "$INSTDIR\airlink.exe"
  Delete "$INSTDIR\libEGL.dll"
  Delete "$INSTDIR\libGLESv2.dll"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\diagnose.cmd"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\AirLink"
  ; Pairings and received files stay (AppData, Downloads\AirLink).
SectionEnd
