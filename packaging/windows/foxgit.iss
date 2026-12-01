; FoxGit Windows installer (Inno Setup 6.3+). The release workflow builds it with:
;   iscc /DAppVersion=0.2.0 /DRepoUrl=https://github.com/owner/repo packaging\windows\foxgit.iss
; -> dist\FoxGit-<version>-windows-x64-setup.exe (expects target\release\foxgit.exe).
;
; Installs for the current user by default (no admin prompt) into %LOCALAPPDATA%\Programs\FoxGit;
; the first page offers "all users" instead. Silent install: Setup.exe /VERYSILENT /CURRENTUSER
; (FoxGit's updater adds /RELAUNCH=1 to start the new version when Setup is done).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\foxgit.exe"
#endif

[Setup]
; Never change AppId: Windows uses it to find the installed copy for updates and uninstall.
AppId={{6B0F3E2A-9C47-4D18-A5E3-1F7C2B9D4E60}
AppName=FoxGit
AppVersion={#AppVersion}
AppVerName=FoxGit {#AppVersion}
AppPublisher=FoxGit contributors
#ifdef RepoUrl
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/issues
AppUpdatesURL={#RepoUrl}/releases
#endif
DefaultDirName={autopf}\FoxGit
DefaultGroupName=FoxGit
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\..\dist
OutputBaseFilename=FoxGit-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\icon\foxgit.ico
UninstallDisplayIcon={app}\FoxGit.exe
UninstallDisplayName=FoxGit
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; An open FoxGit is closed before its files are replaced (asked first, automatic when silent).
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "contextmenu"; Description: "Add ""Open in FoxGit"" to the folder right-click menu"; GroupDescription: "Explorer:"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "FoxGit.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FoxGit"; Filename: "{app}\FoxGit.exe"
Name: "{autodesktop}\FoxGit"; Filename: "{app}\FoxGit.exe"; Tasks: desktopicon

[Registry]
; Right-click a folder (or the empty space inside one) -> Open in FoxGit
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxGit"; ValueType: string; ValueName: ""; ValueData: "Open in FoxGit"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxGit"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FoxGit.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\FoxGit\command"; ValueType: string; ValueName: ""; ValueData: """{app}\FoxGit.exe"" ""%V"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxGit"; ValueType: string; ValueName: ""; ValueData: "Open in FoxGit"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxGit"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\FoxGit.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\FoxGit\command"; ValueType: string; ValueName: ""; ValueData: """{app}\FoxGit.exe"" ""%V"""; Tasks: contextmenu

[Run]
Filename: "{app}\FoxGit.exe"; Description: "{cm:LaunchProgram,FoxGit}"; Flags: nowait postinstall skipifsilent
; FoxGit's own updater runs Setup /VERYSILENT /RELAUNCH=1: start the new version afterwards,
; as the user (not elevated, even for an all-users install).
Filename: "{app}\FoxGit.exe"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;
