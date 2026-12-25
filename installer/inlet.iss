#define Program "..\target\release\inlet.exe"
#define Version GetStringFileInfo(Program, "ProductVersion")

[Setup]
AppId={{B3C5B7E4-52C1-4B0E-9A39-6D0F7C1E8A24}
AppName=Inlet
AppVersion={#Version}
AppVerName=Inlet {#Version}
AppPublisher=akajevtic
AppPublisherURL=https://github.com/akajevtic/inlet
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Inlet
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
AppMutex=Inlet.SingleInstance
SetupIconFile=..\assets\inlet.ico
UninstallDisplayIcon={app}\inlet.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir=..\target
OutputBaseFilename=Inlet-Setup

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "{#Program}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Inlet"; Filename: "{app}\inlet.exe"
Name: "{autodesktop}\Inlet"; Filename: "{app}\inlet.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Inlet"; Flags: dontcreatekey uninsdeletevalue

[UninstallRun]
Filename: "{app}\inlet.exe"; Parameters: "--disconnect"; RunOnceId: "Disconnect"

[Run]
Filename: "{app}\inlet.exe"; Description: "{cm:LaunchProgram,Inlet}"; Flags: nowait postinstall skipifsilent
