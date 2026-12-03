; Fragua installer for Windows (Inno Setup 6). Built by CI (.github/workflows/release.yml):
;   ISCC.exe /DAppVersion=0.3.0 /DSourceExe=..\..\target\release\juan-terminal.exe /DOutputName=Fragua-v0.3.0-x64-setup packaging\windows\fragua.iss
; Per-user install (no admin prompt): %LOCALAPPDATA%\Programs\Fragua.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\juan-terminal.exe"
#endif
#ifndef OutputName
  #define OutputName "Fragua-setup"
#endif

[Setup]
AppId={{6B0F3C8E-5F1D-4C55-9E7A-6A2F0B1C9D42}
AppName=Fragua
AppVersion={#AppVersion}
AppVerName=Fragua {#AppVersion}
AppPublisher=Fragua
AppPublisherURL=https://github.com/judare/fragua
AppSupportURL=https://github.com/judare/fragua/issues
DefaultDirName={autopf}\Fragua
DefaultGroupName=Fragua
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\target\installer
OutputBaseFilename={#OutputName}
SetupIconFile=fragua.ico
UninstallDisplayIcon={app}\Fragua.exe
UninstallDisplayName=Fragua
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
MinVersion=10.0.17763

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "Fragua.exe"; Flags: ignoreversion
Source: "fragua.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Fragua"; Filename: "{app}\Fragua.exe"; IconFilename: "{app}\fragua.ico"
Name: "{autodesktop}\Fragua"; Filename: "{app}\Fragua.exe"; IconFilename: "{app}\fragua.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\Fragua.exe"; Description: "{cm:LaunchProgram,Fragua}"; Flags: nowait postinstall skipifsilent
