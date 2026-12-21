; Inno Setup 6 installer script for Windows 11 Dock
; Builds a lightweight per-user installer (no UAC required, clean Uninstall in Windows Settings).

#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

[Setup]
AppId={{7B6E5C1D-8E92-4F55-9C64-2B4A1E9F8B12}
AppName=Windows 11 Dock
AppVersion={#MyAppVersion}
AppVerName=Windows 11 Dock {#MyAppVersion}
AppPublisher=Windows 11 Dock
AppPublisherURL=https://github.com/QFgood/windows11-Dock
AppSupportURL=https://github.com/QFgood/windows11-Dock/issues
DefaultDirName={autopf}\Windows11Dock
DefaultGroupName=Windows 11 Dock
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist-installer
OutputBaseFilename=Windows11DockSetup-{#MyAppVersion}-x64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
UninstallDisplayName=Windows 11 Dock
UninstallDisplayIcon={app}\dock-app.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "autostart"; Description: "Start Windows 11 Dock automatically when Windows signs in"; GroupDescription: "Startup:"

[Files]
Source: "..\target\release\dock-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\dock-watchdog.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\config.example.toml"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Windows 11 Dock"; Filename: "{app}\dock-app.exe"
Name: "{autodesktop}\Windows 11 Dock"; Filename: "{app}\dock-app.exe"; Tasks: desktopicon

[Registry]
; Optional autostart (also cleanly removed on uninstall)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Windows11Dock"; ValueData: """{app}\dock-app.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\dock-app.exe"; Description: "Launch Windows 11 Dock now"; Flags: nowait postinstall skipifsilent

[Code]
procedure StopRunningDock();
var
  ResultCode: Integer;
begin
  // Gracefully ask any running dock-app.exe to close before overwriting/uninstalling.
  // dock-watchdog.exe automatically restores the Windows 11 taskbar once dock-app exits.
  Exec('taskkill.exe', '/IM dock-app.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(350);
  Exec('taskkill.exe', '/F /IM dock-app.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningDock();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningDock();
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Windows11Dock');
end;
