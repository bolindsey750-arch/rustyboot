#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Source
  #define Source "..\target\release\rustyboot.exe"
#endif

[Setup]
AppId={{B83E5D21-7C4F-4A96-8E12-5F0C9A3D7B64}
AppName=rustyboot
AppVersion={#Version}
AppPublisher=rustyboot
AppPublisherURL=https://github.com/bolindsey750-arch/rustyboot
AppSupportURL=https://github.com/bolindsey750-arch/rustyboot/issues
AppUpdatesURL=https://github.com/bolindsey750-arch/rustyboot/releases
DefaultDirName={autopf}\rustyboot
DefaultGroupName=rustyboot
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=rustyboot-windows-x64-setup
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\rustyboot.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=force

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "{#Source}"; DestDir: "{app}"; DestName: "rustyboot.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "..\LICENSE-LUCIDE"; DestDir: "{app}"; DestName: "LICENSE-LUCIDE.txt"

[Icons]
Name: "{autoprograms}\rustyboot"; Filename: "{app}\rustyboot.exe"
Name: "{autodesktop}\rustyboot"; Filename: "{app}\rustyboot.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rustyboot.exe"; Description: "Launch rustyboot"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM rustyboot.exe"; Flags: runhidden; RunOnceId: "StopApp"
