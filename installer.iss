#ifndef MyAppVersion
  #define MyAppVersion "1.0.3"
#endif

[Setup]
AppId={{D9C8F5A2-7B41-4F29-9A62-6E8B1E2A7F01}
AppName=FlowPKG
AppVersion={#MyAppVersion}
AppVerName=FlowPKG {#MyAppVersion}
AppPublisher=Ziad-Yousfi
DefaultDirName={autopf}\FlowPKG
DefaultGroupName=FlowPKG
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
AllowNoIcons=yes
OutputDir=dist
OutputBaseFilename=FlowPKG_Setup
SetupIconFile=pkg-removebg-preview.ico
UninstallDisplayIcon={app}\FlowPKG.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "contextmenu"; Description: "Ajouter ""Open with FlowPKG"" au menu contextuel des fichiers .pkg"; GroupDescription: "Intégration Windows"

[Files]
Source: "dist\FlowPKG.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "pkg-removebg-preview.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\FlowPKG"; Filename: "{app}\FlowPKG.exe"
Name: "{group}\Désinstaller FlowPKG"; Filename: "{uninstallexe}"
Name: "{autodesktop}\FlowPKG"; Filename: "{app}\FlowPKG.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\Applications\FlowPKG.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "FlowPKG"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Applications\FlowPKG.exe\shell\open"; ValueType: string; ValueData: "Open with FlowPKG"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Applications\FlowPKG.exe\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FlowPKG.exe"",0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Applications\FlowPKG.exe\shell\open\command"; ValueType: string; ValueData: """{app}\FlowPKG.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\.pkg\OpenWithList\FlowPKG.exe"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\.pkg\shell\FlowPKG"; ValueType: string; ValueData: "Open with FlowPKG"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\.pkg\shell\FlowPKG"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FlowPKG.exe"",0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\.pkg\shell\FlowPKG\command"; ValueType: string; ValueData: """{app}\FlowPKG.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu

[Run]
Filename: "{app}\FlowPKG.exe"; Description: "{cm:LaunchProgram,FlowPKG}"; Flags: nowait postinstall skipifsilent
