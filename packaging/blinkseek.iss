; Builds dist\BlinkseekSetup.exe, a per-user installer (no admin rights).
;   ISCC /DAppVersion=2.0.0 /DExe=<path to blinkseek.exe> packaging\blinkseek.iss
; It installs to %LOCALAPPDATA%\Programs\Blinkseek, which is where other programs
; (such as Tern's dock) look for it, and it can be run silently with /VERYSILENT.

#ifndef AppVersion
  #define AppVersion "2.0.0"
#endif
#ifndef Exe
  #define Exe "..\target\release\blinkseek.exe"
#endif

[Setup]
AppId={{6F0C7B1E-2D58-4E1B-9C7A-B11A4C5E2A01}
AppName=Blinkseek
AppVersion={#AppVersion}
AppPublisher=Starmarine06
AppPublisherURL=https://github.com/Starmarine06/Spotlight
DefaultDirName={localappdata}\Programs\Blinkseek
DefaultGroupName=Blinkseek
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=BlinkseekSetup
SetupIconFile=..\assets\blinkseek.ico
UninstallDisplayIcon={app}\blinkseek.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "startup"; Description: "Start Blinkseek when I sign in"; GroupDescription: "Startup:"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "blinkseek.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Blinkseek"; Filename: "{app}\blinkseek.exe"

[Registry]
; The same value the app writes when its own startup switch is turned on.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Blinkseek"; ValueData: """{app}\blinkseek.exe"" --background"; Tasks: startup; Flags: uninsdeletevalue

[Run]
Filename: "{app}\blinkseek.exe"; Description: "Open Blinkseek"; Flags: nowait postinstall skipifsilent
Filename: "{app}\blinkseek.exe"; Parameters: "--background"; Flags: nowait runhidden; Check: WizardSilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM blinkseek.exe"; Flags: runhidden; RunOnceId: "StopBlinkseek"
