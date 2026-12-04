; Hearsmith per-user installer (no administrator rights needed).
;
; Built by .github/workflows/release.yml:
;   ISCC.exe /DAppVersion=0.1.0 /DSourceDir=<dir with the exes> /O<out> hearsmith.iss

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\target\release"
#endif

[Setup]
AppId={{8F2B6C1E-4D7A-4B8E-9C3F-2A1D5E7B9C40}
AppName=Hearsmith
AppVersion={#AppVersion}
AppVerName=Hearsmith {#AppVersion}
AppPublisher=Hearsmith contributors
AppPublisherURL=https://github.com/JulesMellot/hearsmith
AppSupportURL=https://github.com/JulesMellot/hearsmith/issues
AppUpdatesURL=https://github.com/JulesMellot/hearsmith/releases
AppComments=Fix Bluetooth & HDMI audio on Windows: aptX, aptX HD, LDAC, no more hands-free mode, Dolby Atmos & DTS:X setup. Free & open source.
DefaultDirName={localappdata}\Programs\Hearsmith
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=Hearsmith-Setup-{#AppVersion}-x64
SetupIconFile=..\..\assets\hearsmith.ico
UninstallDisplayIcon={app}\hearsmith.ico
UninstallDisplayName=Hearsmith
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=no
ShowLanguageDialog=auto

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
en.StartWithWindows=Start Hearsmith with Windows (recommended)
fr.StartWithWindows=Lancer Hearsmith au démarrage de Windows (recommandé)
en.OpenNow=Open Hearsmith
fr.OpenNow=Ouvrir Hearsmith

[Tasks]
Name: "autostart"; Description: "{cm:StartWithWindows}"

[Files]
Source: "{#SourceDir}\hearsmith.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\hearsmith-helper.exe"; DestDir: "{app}"; Flags: ignoreversion
; Experimental A2DP driver package (release builds only; installed on a
; headset only when the user asks, through the helper).
Source: "{#SourceDir}\a2dp\*"; DestDir: "{app}\a2dp"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\..\assets\hearsmith.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Hearsmith"; Filename: "{app}\hearsmith.exe"; IconFilename: "{app}\hearsmith.ico"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Hearsmith"; ValueData: """{app}\hearsmith.exe"" --background"; Tasks: autostart; Flags: uninsdeletevalue

[Run]
; Interactive install: offer to open the app.
Filename: "{app}\hearsmith.exe"; Description: "{cm:OpenNow}"; Flags: nowait postinstall skipifsilent
; Silent install = automatic update: start the new version again.
Filename: "{app}\hearsmith.exe"; Parameters: "--after-update"; Flags: nowait; Check: WizardSilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { "Start with Windows" may have been turned on from the app menu. }
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Hearsmith');
end;
