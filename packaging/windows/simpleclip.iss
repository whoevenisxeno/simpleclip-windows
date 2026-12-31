#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\SimpleClip"
#endif
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"

[Setup]
AppId={{6C1F2D7E-4A6B-4C55-9E2B-5D3B8A1F0C11}
AppName=SimpleClip
AppVersion={#AppVersion}
AppVerName=SimpleClip {#AppVersion}
AppPublisher=SimpleClip contributors
AppPublisherURL=https://github.com/whoevenisxeno/simpleclip-windows
DefaultDirName={autopf}\SimpleClip
DefaultGroupName=SimpleClip
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
SetupIconFile=..\..\assets\simpleclip.ico
UninstallDisplayIcon={app}\sc-gui.exe
UninstallDisplayName=SimpleClip
OutputDir=..\..\dist
OutputBaseFilename=SimpleClip-{#AppVersion}-Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile=..\..\LICENSE
ChangesEnvironment=yes
CloseApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
ConfirmUninstall=Remove %1 and its add-ons?%n%nYour clips, settings, bookmarks, notes and transcripts stay on this PC, and so do your keys for sharing clips.

[Tasks]
; With settings already there, the switch in the app decides.
Name: "autostart"; Description: "Start SimpleClip when I sign in (recommended: the replay buffer only works while it runs)"; GroupDescription: "Startup:"; Check: not HasOldConfig
Name: "addpath"; Description: "Add the sc command to my PATH"; GroupDescription: "Command line:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "freshsettings"; Description: "Start with fresh settings (my old settings are backed up, and the setup guide runs on first start)"; GroupDescription: "Existing settings found:"; Flags: unchecked; Check: HasOldConfig

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Excludes: "*.ps1"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\SimpleClip"; Filename: "{app}\sc-gui.exe"; WorkingDir: "{app}"
Name: "{group}\Uninstall SimpleClip"; Filename: "{uninstallexe}"
Name: "{autodesktop}\SimpleClip"; Filename: "{app}\sc-gui.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "{#RunKey}"; ValueType: string; ValueName: "SimpleClip"; ValueData: """{app}\scd.exe"""; Tasks: autostart
; Older versions made this and nothing used it.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\SimpleClip"; Flags: deletekey

[Run]
Filename: "{app}\scd.exe"; Description: "Start recording in the background"; Flags: nowait runhidden skipifsilent postinstall
Filename: "{app}\sc-gui.exe"; Description: "Open SimpleClip"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; An update inside the app can bring newer FFmpeg files than Setup knows about.
Type: files; Name: "{app}\avcodec-*.dll"
Type: files; Name: "{app}\avformat-*.dll"
Type: files; Name: "{app}\avutil-*.dll"
Type: files; Name: "{app}\swresample-*.dll"
Type: files; Name: "{app}\swscale-*.dll"

[Code]
const
  EnvKey = 'Environment';

procedure TaskKill(const Args: String);
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), Args, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

// Files in use can't be replaced or removed. Asked nicely first, then made to.
procedure StopApp;
var
  Sc: String;
  ResultCode, Waits: Integer;
begin
  Sc := ExpandConstant('{app}\sc.exe');
  if not FileExists(Sc) then
    Exit;
  TaskKill('/IM sc-gui.exe');
  Exec(Sc, 'quit', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(1500);
  // Older versions of sc don't wait for a clip that is still being saved.
  Waits := 0;
  while CheckForMutexes('Local\SimpleClipDaemon') and (Waits < 100) do
  begin
    Sleep(250);
    Waits := Waits + 1;
  end;
  TaskKill('/F /IM sc-gui.exe /IM scd.exe');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopApp;
  Result := '';
end;

function ConfigPath: String;
begin
  Result := ExpandConstant('{userappdata}\SimpleClip\config\config.toml');
end;

function HasOldConfig: Boolean;
begin
  Result := FileExists(ConfigPath);
end;

function PathHasDir(const Paths, Dir: String): Boolean;
begin
  Result := Pos(';' + Lowercase(Dir) + ';', ';' + Lowercase(Paths) + ';') > 0;
end;

function PathWithoutDir(const Paths, Dir: String): String;
var
  P: Integer;
begin
  Result := ';' + Paths + ';';
  P := Pos(';' + Lowercase(Dir) + ';', Lowercase(Result));
  while P > 0 do
  begin
    Delete(Result, P, Length(Dir) + 1);
    P := Pos(';' + Lowercase(Dir) + ';', Lowercase(Result));
  end;
  Result := Copy(Result, 2, Length(Result) - 2);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Paths: String;
begin
  if (CurStep = ssInstall) and WizardIsTaskSelected('freshsettings') and HasOldConfig then
  begin
    DeleteFile(ConfigPath + '.bak');
    RenameFile(ConfigPath, ConfigPath + '.bak');
  end;
  if CurStep = ssPostInstall then
  begin
    // The app starts with Windows unless its settings say otherwise.
    if not HasOldConfig and not WizardIsTaskSelected('freshsettings') and not WizardIsTaskSelected('autostart') then
    begin
      ForceDirectories(ExtractFileDir(ConfigPath));
      SaveStringToFile(ConfigPath, '[general]' + #13#10 + 'autostart = false' + #13#10, False);
    end;
    if WizardIsTaskSelected('addpath') then
    begin
      // A PATH that is there but can't be read is left alone.
      if (RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) or not RegValueExists(HKCU, EnvKey, 'Path'))
        and not PathHasDir(Paths, ExpandConstant('{app}')) then
      begin
        if (Paths <> '') and (Copy(Paths, Length(Paths), 1) <> ';') then
          Paths := Paths + ';';
        RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Paths + ExpandConstant('{app}'));
      end;
    end;
  end;
end;

procedure RemoveAddons(const Data: String);
var
  Found: TFindRec;
  Exe: String;
  ResultCode: Integer;
begin
  if FindFirst(Data + '\addons\*', Found) then
  begin
    try
      repeat
        Exe := Data + '\addons\' + Found.Name + '\sc-' + Found.Name + '.exe';
        if FileExists(Exe) then
        begin
          TaskKill('/F /IM sc-' + Found.Name + '.exe');
          // These two would delete the keys and the transcripts.
          if (Found.Name <> 'share') and (Found.Name <> 'transcribe') then
            Exec(Exe, '--uninstall', ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, ResultCode);
        end;
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  end;
  DelTree(Data + '\addons', True, True, True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data, Paths: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    StopApp;
    Data := ExpandConstant('{localappdata}\SimpleClip\data');
    RemoveAddons(Data);
    DelTree(Data + '\logs', True, True, True);
    DelTree(Data + '\thumbs', True, True, True);
    DelTree(Data + '\update', True, True, True);
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    // The app writes this one too, so Setup doesn't always know about it.
    RegDeleteValue(HKCU, '{#RunKey}', 'SimpleClip');
    if RegQueryStringValue(HKCU, EnvKey, 'Path', Paths) and PathHasDir(Paths, ExpandConstant('{app}')) then
      RegWriteExpandStringValue(HKCU, EnvKey, 'Path', PathWithoutDir(Paths, ExpandConstant('{app}')));
  end;
end;
