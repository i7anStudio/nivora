; Inno Setup 6 Script for Nivora
; Builds a standalone Windows Setup Wizard (Nivora-Setup-<version>-x64.exe).
; Supports both Full mode (bundling Apache24, PHP, MySQL) and Lite mode.

#define MyAppName "Nivora"
#ifndef MyAppVersion
  #define MyAppVersion "0.5.2"
#endif
#define MyAppPublisher "i7anStudio"
#define MyAppURL "https://github.com/i7anStudio/nivora"
#define MyAppExeName "nivora.exe"

[Setup]
AppId={{8E94C5F1-3D72-4B8E-9F1A-6C20D4817E3B}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Nivora-Setup-{#MyAppVersion}-x64
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/fast
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
Name: "{app}\stacks\apache"
Name: "{app}\stacks\php"
Name: "{app}\stacks\mysql"
Name: "{app}\stacks\python"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICE"; DestDir: "{app}"; Flags: ignoreversion

; Bundle pre-packaged stacks if present in repo root or stacks/
#if DirExists("..\Apache24")
Source: "..\Apache24\*"; DestDir: "{app}\stacks\apache\Apache24"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif
#if DirExists("..\php")
Source: "..\php\*"; DestDir: "{app}\stacks\php\php-bundled"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif
#if DirExists("..\mysql")
Source: "..\mysql\*"; DestDir: "{app}\stacks\mysql\mysql-bundled"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif
#if DirExists("..\phpmyadmin")
Source: "..\phpmyadmin\*"; DestDir: "{app}\phpmyadmin"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif
#if DirExists("..\stacks")
Source: "..\stacks\*"; DestDir: "{app}\stacks"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
#endif

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
