; What the installer changes besides copying files; the uninstaller undoes exactly this.
; Setup is a 32-bit program: Sysnative is how it reaches the 64-bit regsvr32.
!define RULE "PocketCam Bridge"

!macro SetAside DIR
  ; Zoom and others keep the camera DLL loaded. It cannot be overwritten then, but it can be renamed.
  ${If} ${FileExists} "$INSTDIR\native\${DIR}\replay_vcam.dll"
    Delete "$INSTDIR\native\${DIR}\replay_vcam.old"
    Rename "$INSTDIR\native\${DIR}\replay_vcam.dll" "$INSTDIR\native\${DIR}\replay_vcam.old"
    Delete /REBOOTOK "$INSTDIR\native\${DIR}\replay_vcam.old"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro SetAside x64
  !insertmacro SetAside x86
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Registering the PocketCam Bridge camera"
  nsExec::ExecToLog '"$WINDIR\Sysnative\regsvr32.exe" /s "$INSTDIR\native\x64\replay_vcam.dll"'
  Pop $0
  nsExec::ExecToLog '"$WINDIR\SysWOW64\regsvr32.exe" /s "$INSTDIR\native\x86\replay_vcam.dll"'
  Pop $1
  ${If} $0 != 0
  ${OrIf} $1 != 0
    MessageBox MB_ICONEXCLAMATION "The camera could not be registered (codes $0 and $1). Microphone and PC audio still work. Run this installer again to retry." /SD IDOK
  ${EndIf}
  ; Private networks only, and only from the same network.
  DetailPrint "Allowing the phone through Windows Firewall on private networks"
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="${RULE}"'
  Pop $0
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="${RULE}" dir=in action=allow program="$INSTDIR\pocketcam-bridge.exe" enable=yes profile=private remoteip=localsubnet description="Lets your phone reach PocketCam Bridge on your private network"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The firewall rule could not be added (code $0). The phone may not reach this PC until you allow PocketCam Bridge in Windows Firewall." /SD IDOK
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '"$WINDIR\Sysnative\regsvr32.exe" /u /s "$INSTDIR\native\x64\replay_vcam.dll"'
  Pop $0
  nsExec::ExecToLog '"$WINDIR\SysWOW64\regsvr32.exe" /u /s "$INSTDIR\native\x86\replay_vcam.dll"'
  Pop $0
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="${RULE}"'
  Pop $0
  !insertmacro SetAside x64
  !insertmacro SetAside x86
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "PocketCam Bridge"
!macroend
