; Inno Setup script. Build: iscc /DAppVersion=0.1.0 packaging\windows\reidm.iss
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
[Setup]
AppId={{6C1B3A52-7F1E-4B7E-9C3E-5E0D1D2B7A11}
AppName=reIDM
AppVersion={#AppVersion}
AppPublisher=Zektopic
DefaultDirName={autopf}\reIDM
DefaultGroupName=reIDM
PrivilegesRequired=lowest
OutputDir=..\..\dist
OutputBaseFilename=reIDM-setup-{#AppVersion}
SetupIconFile=..\..\packaging\icon\reidm.ico
UninstallDisplayIcon={app}\reIDM.ico
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
ArchitecturesAllowed=x64compatible
; reIDM's service runs all the time, so an upgrade always finds reidm.exe in use. [Code] stops
; it before any file is copied; Restart Manager is told to stay out of it, since it can't close a
; program without a window and would only ask the user about it.
CloseApplications=no

[Files]
Source: "..\..\target\release\reidm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\reidm-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\reidm-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\docs\*.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\CHANGELOG.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "com.zektopic.reidm.json"; DestDir: "{app}"; Flags: ignoreversion
; reIDM's own browser extension, for the browser's "Load unpacked"
Source: "..\..\extension\*"; DestDir: "{app}\extension"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\..\packaging\icon\reidm.ico"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "links"; Description: "Offer reIDM for magnet links, .torrent files and reidm:// links"; Flags: unchecked

[Registry]
; The host reIDM's own extension uses to start reIDM when it is not running
Root: HKCU; Subkey: "Software\Google\Chrome\NativeMessagingHosts\com.zektopic.reidm"; ValueType: string; ValueData: "{app}\com.zektopic.reidm.json"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Microsoft\Edge\NativeMessagingHosts\com.zektopic.reidm"; ValueType: string; ValueData: "{app}\com.zektopic.reidm.json"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.zektopic.reidm"; ValueType: string; ValueData: "{app}\com.zektopic.reidm.json"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Vivaldi\NativeMessagingHosts\com.zektopic.reidm"; ValueType: string; ValueData: "{app}\com.zektopic.reidm.json"; Flags: uninsdeletekey
; Start the daemon at login. An update keeps what was chosen in Options since, which deletes this value.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "reIDM"; ValueData: """{app}\reidm-gui.exe"" --background"; Flags: uninsdeletevalue; Check: StartsAtLogin

[Icons]
Name: "{group}\reIDM"; Filename: "{app}\reidm-gui.exe"; IconFilename: "{app}\reIDM.ico"
Name: "{autodesktop}\reIDM"; Filename: "{app}\reidm-gui.exe"; IconFilename: "{app}\reIDM.ico"
; On the web: Windows has nothing to open a .md file with, and the pictures aren't installed
Name: "{group}\reIDM user guide"; Filename: "https://github.com/Zektopic/reIDM/blob/main/docs/USER_GUIDE.md"
Name: "{group}\reIDM browser extension folder"; Filename: "{app}\extension"

[Run]
; The program writes these entries itself, for this user only, as its own Options do: the two
; can't come to differ, and the uninstaller takes back whichever of them wrote.
Filename: "{app}\reidm-gui.exe"; Parameters: "--register-links"; Flags: runhidden; Tasks: links
; Start the service again whatever happens to the checkbox below, so an upgrade doesn't leave the
; browser without reIDM until the next login. The window reuses it.
Filename: "{app}\reidm-gui.exe"; Parameters: "--background"; Flags: nowait runhidden
Filename: "{app}\reidm-gui.exe"; Description: "Open reIDM now"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; The service registers the helper for more browsers than Setup does (Firefox, Chromium), and for
; other managers' extensions: all of it goes, before the program that knows where it is.
Filename: "{app}\reidm.exe"; Parameters: "uninstall-host"; Flags: runhidden; RunOnceId: "UninstallHost"
Filename: "{app}\reidm-gui.exe"; Parameters: "--unregister-links"; Flags: runhidden; RunOnceId: "UnregisterLinks"

[Code]
var
  // Whether this Setup is the first one here, looked at before it writes anything.
  FirstInstall: Boolean;

function InitializeSetup(): Boolean;
begin
  FirstInstall := not RegKeyExists(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6C1B3A52-7F1E-4B7E-9C3E-5E0D1D2B7A11}_is1');
  Result := True;
end;

function StartsAtLogin(): Boolean;
begin
  Result := FirstInstall or RegValueExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'reIDM');
end;

// Stop every reIDM program running from the install folder (the service, the window, a native
// host the browser started) so their files can be replaced or removed. Without this, Setup
// fails with "DeleteFile failed; code 5" (access denied) on reidm.exe. Only processes started
// from this folder are stopped, never another copy of reIDM. The service saves its list as it
// changes, so unfinished downloads resume where they were.
//
// A reIDM started as administrator can't be stopped from here, and its path can't even be read.
// It is reported instead, so Setup can say what to do rather than fail on the first file.
// Returns False when such a process is left.
function StopReidm(const Dir: String): Boolean;
var
  Folder, Script: String;
  Code: Integer;
begin
  // A quote in the folder name would end PowerShell's string early; doubled, it is literal.
  Folder := AddBackslash(Dir);
  StringChangeEx(Folder, '''', '''''', True);
  Script :=
    '$f = ''' + Folder + '''; ' +
    '$mine = { $_.Name -like ''reidm*'' -and (-not $_.ExecutablePath -or $_.ExecutablePath.StartsWith($f, [StringComparison]::OrdinalIgnoreCase)) }; ' +
    // More than once: one that was just starting another, or a window that starts its service again,
    // is seen only on the next look.
    'for ($i = 0; $i -lt 6; $i++) { ' +
    '$left = @(Get-CimInstance Win32_Process | Where-Object $mine); if (-not $left) { exit 0 }; ' +
    '$left | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; ' +
    // Windows releases a stopped program's files a moment after it exits.
    'Start-Sleep -Milliseconds 800 }; ' +
    'if (Get-CimInstance Win32_Process | Where-Object $mine) { exit 1 }';
  // If PowerShell itself can't run, carry on as before rather than block the install.
  Result := not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "' + Script + '"',
    '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 1);
end;

const
  StillRunning = 'reIDM is still running, and Setup can''t stop it: it was probably started as ' +
    'administrator.' + #13#10#13#10 + 'Close it in Task Manager (Details tab: end reidm.exe and ' +
    'reidm-gui.exe), or restart Windows, then run Setup again.';

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if StopReidm(ExpandConstant('{app}')) then
    Result := ''
  else
    Result := StillRunning;
end;

function InitializeUninstall(): Boolean;
begin
  Result := StopReidm(ExpandConstant('{app}'));
  if not Result then
    MsgBox(StillRunning, mbError, MB_OK);
end;
