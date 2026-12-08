#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#ifndef AppArch
  #define AppArch "x64"
#endif

#ifndef SourceDir
  #define SourceDir "dist\niubash-v" + AppVersion + "-win-" + AppArch
#endif

#ifndef OutputDir
  #define OutputDir "dist"
#endif

#define AppName "Niubash"
#define AppPublisher "Unixwin"
#define AppUrl "https://github.com/unixwin/niubash"
#define AppExeName "niu.exe"
#define AppId "{{7D8B7341-8F4D-4C56-91F0-4AD220D41DB1}"

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
; niubash#1144: two install modes, per user by default. Without an override
; Setup runs in non-administrative install mode and never elevates: the
; per-user program folder (LocalAppData\Programs), the HKCU uninstall entry,
; the user PATH. An all-users install is an explicit opt-in, either the
; install-mode dialog Setup shows at start or /ALLUSERS on the command line
; (/CURRENTUSER forces per-user), and only that choice elevates: the "auto"
; folder constants then resolve to the machine-wide program folder and the
; all-users shell folders, the uninstall entry goes to HKLM, and the PATH
; task writes the system PATH. UsePreviousPrivileges keeps an upgrade in the
; mode the existing install was made in, so neither mode is ever silently
; migrated into the other; self-update always passes the mode explicitly.
; Elevated or not, the write surface stays {app}, the Inno-managed shell
; folders, and the two Environment\Path values (tests/installer_surface.rs).
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
UsePreviousPrivileges=yes
OutputDir={#OutputDir}
OutputBaseFilename=niubash-v{#AppVersion}-win-{#AppArch}-setup
SetupIconFile=..\assets\niubash-icon.ico
; Payload license hygiene: surface niubash's own MIT license at install
; time. Inno reads LicenseFile from the staged tree at compile time (same
; {#SourceDir} shape the [Files] sweep below copies), so the wizard shows
; the exact LICENSE that ships inside {app}; the bundled third-party
; payload licenses live beside it under {app}\licenses.
LicenseFile={#SourceDir}\LICENSE
UninstallDisplayIcon={app}\{#AppExeName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=yes
CloseApplications=yes
CloseApplicationsFilter=niu.exe
RestartApplications=no
#if AppArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
; niubash#1144: one PATH task per install mode, so each states the scope it
; writes; the Check hides the other mode's task (a hidden task is never
; selected). "path" keeps its name so per-user upgrades keep the remembered
; choice.
Name: "path"; Description: "Add Niubash to my user PATH"; Flags: checkedonce; Check: not IsAdminInstallMode
Name: "machinepath"; Description: "Add Niubash to the system PATH for all users"; Flags: checkedonce; Check: IsAdminInstallMode
; niubash#1144: the Windows Terminal profile ships as a WT fragment, never
; by rewriting settings.json. Its home follows the install mode: a per-user
; install writes it into the starting account's LocalAppData fragments,
; an all-users install into the ProgramData fragments every account sees
; (the two [Run] steps below split along exactly that line).
Name: "wtprofile"; Description: "Add or update the Windows Terminal profile"; Flags: checkedonce
; niubash#211: the desktop shortcut exists so the WT form has something to
; upgrade; default checked — the WT experience is the owner-preferred default.
; niubash#313 (R3) disclosure: this task name is new in 1.4.x. Silent installs
; and upgrades (/SILENT, /VERYSILENT) never show the task page, and Inno's
; UsePreviousTasks default has no saved selection for a NEW task name — so
; silent upgrades of 1.3.x machines run this task with its default (checked)
; state and GROW a desktop icon without being asked. Owner ruling: the
; behavior is intended, and it is disclosed in the release notes
; (CHANGELOG Unreleased); interactive installs keep remembering an unchecked
; choice.
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: checkedonce
Name: "associate"; Description: "Add Niubash to the ""Open with"" list for .sh and .bash files"; Flags: checkedonce
Name: "associatedefault"; Description: "Use Niubash for .sh when no default is set"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

; niubash#1144: the shell-root skeleton niu prepares under its winuxcmd root
; at every start (niubash_runtime::shell::SHELL_ROOT_SKELETON; the two lists
; are pinned together by tests/installer_surface.rs). An all-users tree is
; administrator-owned, so an unelevated session cannot create these: Setup
; provisions them while it holds the rights. Never add a Permissions
; parameter here: usr\local\bin heads every session's PATH, and a directory
; ordinary accounts could write would let any of them plant commands that
; every other account then runs. uninsalwaysuninstall removes each one when
; empty, even where an earlier session created it before Setup logged it.
[Dirs]
Name: "{app}\winuxcmd\bin"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\usr\bin"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\usr\local\bin"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\etc"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\var"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\dev"; Flags: uninsalwaysuninstall
Name: "{app}\winuxcmd\dev\shm"; Flags: uninsalwaysuninstall

; niubash#313 (R4): [Files] overwrites but never removes — a file an earlier
; build shipped and the current payload retired survives every upgrade (and,
; sitting in {app} after uninstall, keeps the directory alive). Sweep the
; known retired names before extraction; new retirements add a line here.
[InstallDelete]
; The reverted dual-name build (071d16e) shipped niu.exe AND niubash.exe; the
; revert (0999540) stopped shipping the second binary but never removed it
; from upgraded machines.
Type: files; Name: "{app}\niubash.exe"
; Self-update-era stray rollback backups observed on real machines; dead
; weight once a full installer payload replaces the tree.
Type: files; Name: "{app}\niu.exe.old-*"
; niubash#376 (hygiene rule): {app}\winuxcmd\bin is THE PATH entry directory,
; and dead payloads inside it make the active entry set unauditable. Earlier
; updaters parked retired faces aside and never swept them (observed live:
; bash.exe.bak-1.4.0, sh.exe.old-shposix, 226,816 B each); the current
; relinker parks as <name>.niu-old-<pid> and drops it, but a crash between
; the two steps leaves the parked shape behind. PATHEXT matches none of
; these, so nothing is shadowed — sweep the retired-name shapes anyway,
; never the live entry names. The wildcards match generated shapes only;
; a user file deliberately named with one of these suffixes inside these
; two app-owned directories would be swept with them.
Type: files; Name: "{app}\winuxcmd\bin\*.bak-*"
Type: files; Name: "{app}\winuxcmd\bin\*.old-*"
Type: files; Name: "{app}\winuxcmd\bin\*.niu-old-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.bak-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.old-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.niu-old-*"

; niubash#313 (R4): the same strays must not survive uninstall — processed
; after the uninstall log replay, so they cannot pin {app} behind.
[UninstallDelete]
Type: files; Name: "{app}\niubash.exe"
Type: files; Name: "{app}\niu.exe.old-*"
Type: files; Name: "{app}\winuxcmd\bin\*.bak-*"
Type: files; Name: "{app}\winuxcmd\bin\*.old-*"
Type: files; Name: "{app}\winuxcmd\bin\*.niu-old-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.bak-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.old-*"
Type: files; Name: "{app}\winuxcmd\usr\bin\*.niu-old-*"
; niubash#1144: the Windows Terminal fragment directory, deleted per
; install mode. The per-user fragment lives in the uninstalling account's
; LocalAppData; the all-users fragment lives in the machine-wide app-data
; root, shared by every account. These are the only two [UninstallDelete]
; names outside {app}; tests/installer_surface.rs sanctions exactly these
; two paths and nothing else under those roots.
Type: filesandordirs; Name: "{localappdata}\Microsoft\Windows Terminal\Fragments\Niubash"; Check: not IsAdminInstallMode
Type: filesandordirs; Name: "{commonappdata}\Microsoft\Windows Terminal\Fragments\Niubash"; Check: IsAdminInstallMode

; niubash#211/#1144: the one and only shortcut form — direct niu.exe in
; both install modes. The WT-form rewrite that used to replace these links
; after install is retired (§6): if the default terminal delegation is
; Windows Terminal the link opens there, otherwise in conhost, and neither
; case ever changes the .lnk.
; niubash#1144: the working directory is the literal %USERPROFILE%, which
; the shell expands when the link is launched, never a profile path expanded
; at install time: in an all-users install these links sit in the shared
; Start menu and desktop, and every account must start in its own profile,
; not in the profile of whoever ran Setup.
[Icons]
Name: "{group}\Niubash"; Filename: "{app}\{#AppExeName}"; WorkingDir: "%USERPROFILE%"; IconFilename: "{app}\assets\niubash-icon.ico"
Name: "{autodesktop}\Niubash"; Filename: "{app}\{#AppExeName}"; WorkingDir: "%USERPROFILE%"; IconFilename: "{app}\assets\niubash-icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\winuxcmd\usr\bin\winuxcmd.exe"; Parameters: "wpm links rebuild --root ""{app}\winuxcmd"" --force"; WorkingDir: "{app}\winuxcmd\usr\bin"; StatusMsg: "Activating WinuxCmd command links..."; Flags: runhidden waituntilterminated
; unixwin/niubash#468: `wpm links rebuild` reconciles only what `.wpm` state
; and the builtin applet table declare, and the bundled install ships no
; .wpm state — so the package shims (usr\bin\awk.exe, gawk.exe) are outside
; its set. An upgrade replaces winuxcmd.exe under its own name and leaves
; those links on the previous image's inode (1.4.1 shipped this as stale
; 1.1.7-era awk.exe/gawk.exe). niu owns the bundled shim set: this step
; parks and relinks every declared name that is not the current image, and
; upgrades extracted copies to real hardlinks.
Filename: "{app}\{#AppExeName}"; Parameters: "--relink-bundled-shims --force --quiet"; WorkingDir: "{app}"; StatusMsg: "Relinking bundled command shims..."; Flags: runhidden waituntilterminated
; unixwin/niubash#377: the shell faces become hardlinks to the real binary
; instead of the forwarding shims the package ships (one process saved per
; `bash -c`/`sh -c`). Idempotent; also refreshes names left on the previous
; inode when an update replaced niu.exe. The shims stay the fallback wherever
; hardlinks are unavailable.
Filename: "{app}\{#AppExeName}"; Parameters: "--relink-shells --force --quiet"; WorkingDir: "{app}"; StatusMsg: "Linking bash and sh to the shell..."; Flags: runhidden waituntilterminated
; niubash#1144: the WT profile step writes a fragment whose home follows
; the install mode, so it is split in two. Per-user: the fragment belongs
; to the account that started Setup, so the step runs as that account
; (runasoriginaluser), not as any administrator the install elevated into.
; All-users: the fragment belongs in the machine-wide fragments folder, so
; the step deliberately keeps Setup's elevated identity (NO
; runasoriginaluser) — running it as the original user would strand the
; fragment in the installing administrator's own LocalAppData, where no
; other account would ever see it.
Filename: "{app}\{#AppExeName}"; Parameters: "--install-wt-profile --quiet"; StatusMsg: "Adding Windows Terminal profile..."; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: wtprofile; Check: not IsAdminInstallMode
Filename: "{app}\{#AppExeName}"; Parameters: "--install-wt-profile --quiet"; StatusMsg: "Adding Windows Terminal profile..."; Flags: runhidden waituntilterminated; Tasks: wtprofile; Check: IsAdminInstallMode
; niubash#1144: no --install-wt-shortcuts step. Both modes keep the single
; direct niu.exe shortcut form (the [Icons] entries above); the retired
; command stays as a deprecated no-op for external scripts only.
; niubash#1144: the associate step is split by install mode for the same
; reason. Per-user writes the starting account's HKCU classes
; (runasoriginaluser as an explicit guard — a per-user install never
; elevates anyway). All-users writes HKLM through `--scope machine` and
; must NOT carry runasoriginaluser: the step borrows Setup's elevated
; identity, so the entries land in the machine hive every account can
; see — never in the installing administrator's own HKCU, where no other
; account could find them.
Filename: "{app}\{#AppExeName}"; Parameters: "associate --scope user --quiet"; WorkingDir: "{app}"; StatusMsg: "Registering .sh and .bash file associations..."; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: associate and not associatedefault; Check: not IsAdminInstallMode
Filename: "{app}\{#AppExeName}"; Parameters: "associate --scope machine --quiet"; WorkingDir: "{app}"; StatusMsg: "Registering .sh and .bash file associations..."; Flags: runhidden waituntilterminated; Tasks: associate and not associatedefault; Check: IsAdminInstallMode
Filename: "{app}\{#AppExeName}"; Parameters: "associate --set-default --scope user --quiet"; WorkingDir: "{app}"; StatusMsg: "Registering .sh and .bash file associations..."; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: associate and associatedefault; Check: not IsAdminInstallMode
Filename: "{app}\{#AppExeName}"; Parameters: "associate --set-default --scope machine --quiet"; WorkingDir: "{app}"; StatusMsg: "Registering .sh and .bash file associations..."; Flags: runhidden waituntilterminated; Tasks: associate and associatedefault; Check: IsAdminInstallMode

[Code]
const
  // niubash#1144: the two PATH values the installer may write. The per-user
  // install (non-administrative mode) owns the HKCU one; only an all-users
  // install (administrative mode) touches the system one under HKLM.
  NiubashUserEnvironmentKey = 'Environment';
  NiubashMachineEnvironmentKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  NiubashPathValueName = 'Path';
  // niubash#1144: Inno uninstall registration subkey shared by both modes
  // (HKCU for per-user, HKLM for all-users). Used read-only in
  // InitializeSetup to detect an opposite-mode installation.
  NiubashUninstallSubkey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{7D8B7341-8F4D-4C56-91F0-4AD220D41DB1}_is1';
  NiubashHwndBroadcast = $FFFF;
  NiubashSettingChangeMessage = $001A;
  NiubashSendMessageAbortIfHung = $0002;

function SendMessageTimeout(hWnd: Longint; Msg: Longint; wParam: Longint; lParam: string; fuFlags: Longint; uTimeout: Longint; var lpdwResult: Longint): Longint;
  external 'SendMessageTimeoutW@user32.dll stdcall';
function TrimPathSeparators(Value: string): string;
begin
  Result := Value;
  while (Length(Result) > 3) and
    ((Result[Length(Result)] = '\') or (Result[Length(Result)] = '/')) do
  begin
    Delete(Result, Length(Result), 1);
  end;
end;

// niubash#1144: PATH values are edited entry by entry, never by substring.
// A substring replace can clip a longer entry that merely starts with this
// install's directory, and misses a spelling that differs only by case or a
// trailing separator; on the system PATH such a slip would break every
// account on the machine, so both scopes share this entry-exact form.
function SamePathEntry(Entry: string; Dir: string): Boolean;
begin
  Result := SameText(TrimPathSeparators(RemoveQuotes(Trim(Entry))), TrimPathSeparators(Dir));
end;

function PathHasEntry(PathValue: string; Dir: string): Boolean;
var
  Rest: string;
  Entry: string;
  Separator: Integer;
begin
  Result := False;
  Rest := PathValue;
  while (not Result) and (Rest <> '') do
  begin
    Separator := Pos(';', Rest);
    if Separator = 0 then
    begin
      Entry := Rest;
      Rest := '';
    end
    else
    begin
      Entry := Copy(Rest, 1, Separator - 1);
      Delete(Rest, 1, Separator);
    end;
    Result := SamePathEntry(Entry, Dir);
  end;
end;

function PathWithEntryAppended(PathValue: string; Dir: string): string;
begin
  Result := PathValue;
  if (Result <> '') and (Result[Length(Result)] <> ';') then
  begin
    Result := Result + ';';
  end;
  Result := Result + Dir;
end;

// Drop every entry naming AppDir or BinDir; every other entry, empty ones
// and a trailing separator included, survives byte for byte.
function PathWithoutEntries(PathValue: string; AppDir: string; BinDir: string): string;
var
  Rest: string;
  Entry: string;
  Separator: Integer;
  KeptAny: Boolean;
  Done: Boolean;
begin
  Result := '';
  KeptAny := False;
  Rest := PathValue;
  Done := False;
  while not Done do
  begin
    Separator := Pos(';', Rest);
    if Separator = 0 then
    begin
      Entry := Rest;
      Done := True;
    end
    else
    begin
      Entry := Copy(Rest, 1, Separator - 1);
      Delete(Rest, 1, Separator);
    end;
    if not (SamePathEntry(Entry, AppDir) or SamePathEntry(Entry, BinDir)) then
    begin
      if KeptAny then
      begin
        Result := Result + ';';
      end;
      Result := Result + Entry;
      KeptAny := True;
    end;
  end;
end;

procedure BroadcastEnvironmentChange();
var
  ResultCode: Longint;
begin
  SendMessageTimeout(
    NiubashHwndBroadcast,
    NiubashSettingChangeMessage,
    0,
    'Environment',
    NiubashSendMessageAbortIfHung,
    5000,
    ResultCode
  );
end;

// niubash#1144: the one read and the one write of each PATH scope.
// MachineScope selects the system value under HKLM, otherwise the user value
// under HKCU.
function ReadPathValue(MachineScope: Boolean; var PathValue: string): Boolean;
begin
  if MachineScope then
  begin
    Result := RegQueryStringValue(HKEY_LOCAL_MACHINE, NiubashMachineEnvironmentKey, NiubashPathValueName, PathValue);
  end
  else
  begin
    Result := RegQueryStringValue(HKEY_CURRENT_USER, NiubashUserEnvironmentKey, NiubashPathValueName, PathValue);
  end;
end;

procedure WritePathValue(MachineScope: Boolean; PathValue: string);
begin
  if MachineScope then
  begin
    // The system value is written by an administrative run only; nothing a
    // per-user install executes can reach it.
    if IsAdminInstallMode then
    begin
      RegWriteExpandStringValue(HKEY_LOCAL_MACHINE, NiubashMachineEnvironmentKey, NiubashPathValueName, PathValue);
    end;
  end
  else
  begin
    RegWriteExpandStringValue(HKEY_CURRENT_USER, NiubashUserEnvironmentKey, NiubashPathValueName, PathValue);
  end;
end;

procedure AddInstallDirsToPath(MachineScope: Boolean);
var
  PathValue: string;
  AppDir: string;
  WinuxCmdBinDir: string;
  Changed: Boolean;
begin
  AppDir := ExpandConstant('{app}');
  // niubash#1140: {app}\winuxcmd\bin is the PATH entry directory for
  // wpm-installed commands (niubash#376), and the uninstall sweep already
  // removed it (niubash#313) — but the add side only ever wrote {app}, and
  // exited early when {app} was already present, so no install ever added
  // the bin entry and upgrades never gained it.
  // Add each entry iff missing; write and broadcast once, only on change.
  WinuxCmdBinDir := AppDir + '\winuxcmd\bin';
  if not ReadPathValue(MachineScope, PathValue) then
  begin
    if MachineScope then
    begin
      // niubash#1144: the system PATH always exists. A read that fails must
      // never turn into a write of a PATH that holds only these two entries.
      Log('Niubash: the system PATH value could not be read; it was left unchanged.');
      Exit;
    end;
    PathValue := '';
  end;

  Changed := False;
  if not PathHasEntry(PathValue, AppDir) then
  begin
    PathValue := PathWithEntryAppended(PathValue, AppDir);
    Changed := True;
  end;
  if not PathHasEntry(PathValue, WinuxCmdBinDir) then
  begin
    PathValue := PathWithEntryAppended(PathValue, WinuxCmdBinDir);
    Changed := True;
  end;

  if Changed then
  begin
    WritePathValue(MachineScope, PathValue);
    BroadcastEnvironmentChange();
  end;
end;

procedure RemoveInstallDirsFromPath(MachineScope: Boolean);
var
  PathValue: string;
  NewValue: string;
  AppDir: string;
begin
  AppDir := ExpandConstant('{app}');
  // niubash#313 (R1): wpm's install-time `links rebuild` puts
  // {app}\winuxcmd\bin on the PATH, but the uninstall only removed {app} —
  // every uninstall left that dangling entry behind. Sweep both.
  if not ReadPathValue(MachineScope, PathValue) then
  begin
    Exit;
  end;

  NewValue := PathWithoutEntries(PathValue, AppDir, AppDir + '\winuxcmd\bin');
  if NewValue <> PathValue then
  begin
    WritePathValue(MachineScope, NewValue);
    BroadcastEnvironmentChange();
  end;
end;

function InitializeSetup(): Boolean;
var
  OtherRoot: Integer;
  OtherPath: string;
  OtherModeLabel: string;
  TargetModeLabel: string;
  MessageText: string;
begin
  Result := True;
  // niubash#1144 (acceptance #3): detect an existing installation of the
  // opposite mode and prompt the user to uninstall it first instead of
  // silently coexisting. Upgrades of the same mode keep their hive and
  // pass through untouched.
  if IsAdminInstallMode then
  begin
    OtherRoot := HKEY_CURRENT_USER;
    OtherModeLabel := 'per-user';
    TargetModeLabel := 'all-users';
  end
  else
  begin
    OtherRoot := HKEY_LOCAL_MACHINE;
    OtherModeLabel := 'all-users';
    TargetModeLabel := 'per-user';
  end;

  if RegKeyExists(OtherRoot, NiubashUninstallSubkey) then
  begin
    OtherPath := '';
    RegQueryStringValue(OtherRoot, NiubashUninstallSubkey, 'Inno Setup: App Path', OtherPath);
    if OtherPath <> '' then
    begin
      MessageText :=
        'An existing ' + OtherModeLabel + ' Niubash installation was found at:' + #13#10 +
        '  ' + OtherPath + #13#10#13#10 +
        'To avoid conflicting installations on PATH, please uninstall the existing ' +
        OtherModeLabel + ' copy from Windows Settings (Installed apps) before ' +
        'installing in ' + TargetModeLabel + ' mode.';
    end
    else
    begin
      MessageText :=
        'An existing ' + OtherModeLabel + ' Niubash installation was detected.' + #13#10#13#10 +
        'To avoid conflicting installations on PATH, please uninstall the existing ' +
        OtherModeLabel + ' copy from Windows Settings (Installed apps) before ' +
        'installing in ' + TargetModeLabel + ' mode.';
    end;
    SuppressibleMsgBox(MessageText, mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  { niubash#511: silent updates used to pre-kill niu.exe with
    `taskkill /IM niu.exe /F` at ssInstall. That force-kill shape is part
    of the Behavior:Win32/DefenseEvasion.A!ml fingerprint audited in
    issue #511, and it is redundant: [Setup] declares CloseApplications=yes
    with CloseApplicationsFilter=niu.exe (Restart Manager graceful
    close), and `niu --self-update` already passes /CLOSEAPPLICATIONS
    /FORCECLOSEAPPLICATIONS. A silent install run WITHOUT those switches
    now fails on locked files instead of force-killing the user's
    shell. }

  if CurStep = ssPostInstall then
  begin
    // niubash#1144: each PATH task exists only in its own install mode (see
    // the Check parameters in [Tasks]), so at most one of these runs.
    if WizardIsTaskSelected('path') then
    begin
      AddInstallDirsToPath(False);
    end;
    if WizardIsTaskSelected('machinepath') then
    begin
      AddInstallDirsToPath(True);
    end;
  end;
end;

// niubash#1144: association removal mirrors the two [Run] rows — an
// all-users install removes its HKLM entries (`--scope machine`), a
// per-user install its HKCU ones (`--scope user`). The mode is probed from
// the uninstall registration itself (an HKLM registration means all-users),
// because at uninstall time IsAdminInstallMode is also True for an elevated
// uninstall of a per-user install and cannot tell the scopes apart. A
// failed removal surfaces only in the uninstall log; it never blocks the
// uninstall.
procedure RemoveAppFileAssociations();
var
  AppExe: string;
  ResultCode: Integer;
  ScopeArgs: string;
begin
  AppExe := ExpandConstant('{app}\{#AppExeName}');
  if FileExists(AppExe) then
  begin
    if RegKeyExists(HKEY_LOCAL_MACHINE, NiubashUninstallSubkey) then
    begin
      ScopeArgs := 'associate --remove --scope machine --quiet';
    end
    else
    begin
      ScopeArgs := 'associate --remove --scope user --quiet';
    end;
    Exec(AppExe, ScopeArgs, ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RemoveAppFileAssociations();
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    // niubash#1144: at uninstall time IsAdminInstallMode is also True for an
    // elevated uninstall of a per-user install, so it cannot tell the two
    // scopes apart. Both sweeps are exact-entry (this install's directory
    // and its winuxcmd\bin only), so the user sweep always runs and the
    // system sweep runs whenever the uninstaller holds administrator rights.
    RemoveInstallDirsFromPath(False);
    if IsAdminInstallMode then
    begin
      RemoveInstallDirsFromPath(True);
    end;
  end;
end;




