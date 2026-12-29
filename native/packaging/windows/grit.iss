; iscc /DVersion=1.2.3 /DBinary=path\grit-app.exe /DLicenses=path\licenses /DOutDir=path grit.iss
[Setup]
AppId={{7C2B8E54-3A6D-4F1B-9C0E-5D8A2F4B6E31}
AppName=GRIT
AppVersion={#Version}
AppPublisher=GRIT
DefaultDirName={autopf}\GRIT
DisableProgramGroupPage=yes
; per-user by default, so no administrator prompt
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\icons\grit.ico
UninstallDisplayIcon={app}\grit.ico
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutDir}
OutputBaseFilename=GRIT-{#Version}-windows-x64-setup

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "GRIT.exe"; Flags: ignoreversion
Source: "..\icons\grit.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Licenses}\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\GRIT"; Filename: "{app}\GRIT.exe"; IconFilename: "{app}\grit.ico"
Name: "{autodesktop}\GRIT"; Filename: "{app}\GRIT.exe"; IconFilename: "{app}\grit.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\GRIT.exe"; Description: "{cm:LaunchProgram,GRIT}"; Flags: nowait postinstall skipifsilent
