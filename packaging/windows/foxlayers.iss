; FoxLayers Windows installer (Inno Setup 6.3+). The release workflow builds it with:
;   iscc /DAppVersion=0.2.0 /DRepoUrl=https://github.com/owner/repo packaging\windows\foxlayers.iss
; -> dist\FoxLayers-<version>-windows-x64-setup.exe (expects target\release\foxlayers.exe).
;
; Installs for the current user by default (no admin prompt) into %LOCALAPPDATA%\Programs\FoxLayers;
; the first page offers "all users" instead. Silent install: Setup.exe /VERYSILENT /CURRENTUSER
; (FoxLayers's updater adds /RELAUNCH=1 to start the new version when Setup is done).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\foxlayers.exe"
#endif

[Setup]
; Never change AppId: Windows uses it to find the installed copy for updates and uninstall.
AppId={{6B0F3E2A-9C47-4D18-A5E3-1F7C2B9D4E60}
AppName=FoxLayers
AppVersion={#AppVersion}
AppVerName=FoxLayers {#AppVersion}
AppPublisher=FoxLayers contributors
#ifdef RepoUrl
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/issues
AppUpdatesURL={#RepoUrl}/releases
#endif
DefaultDirName={autopf}\FoxLayers
DefaultGroupName=FoxLayers
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\..\dist
OutputBaseFilename=FoxLayers-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\icon\foxlayers.ico
UninstallDisplayIcon={app}\FoxLayers.exe
UninstallDisplayName=FoxLayers
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; An open FoxLayers is closed before its files are replaced (asked first, automatic when silent).
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "contextmenu"; Description: "Add ""Open in FoxLayers"" to the folder right-click menu"; GroupDescription: "Explorer:"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "FoxLayers.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FoxLayers"; Filename: "{app}\FoxLayers.exe"
Name: "{autodesktop}\FoxLayers"; Filename: "{app}\FoxLayers.exe"; Tasks: desktopicon

[Registry]
; Right-click a folder (or the empty space inside one) -> Open in FoxLayers
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxLayers"; ValueType: string; ValueName: ""; ValueData: "Open in FoxLayers"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxLayers"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FoxLayers.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxLayers\command"; ValueType: string; ValueName: ""; ValueData: """{app}\FoxLayers.exe"" ""%V"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxLayers"; ValueType: string; ValueName: ""; ValueData: "Open in FoxLayers"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxLayers"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FoxLayers.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxLayers\command"; ValueType: string; ValueName: ""; ValueData: """{app}\FoxLayers.exe"" ""%V"""; Tasks: contextmenu

[Run]
Filename: "{app}\FoxLayers.exe"; Description: "{cm:LaunchProgram,FoxLayers}"; Flags: nowait postinstall skipifsilent
; FoxLayers's own updater runs Setup /VERYSILENT /RELAUNCH=1: start the new version afterwards,
; as the user (not elevated, even for an all-users install).
Filename: "{app}\FoxLayers.exe"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;
