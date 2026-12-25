; Установщик Nox v0.2.7 (Inno Setup 6, Windows 10/11 x64)
; Рекомендуется сохранять в UTF-8 с BOM при сборке на системах с не-кириллической кодовой страницей.

#define MyAppName "Nox"
#define MyAppVersion "0.2.7"
#define MyAppPublisher "Miha876"
#define MyAppURL "https://github.com/Miha876/Nox"
#define MyAppExeName "Nox.exe"
#define MyAppIdentifier "io.github.miha876.nox"
#define MyTaskName "NoxAutostart"
#define MyInstallIdFile "nox-install.id"

[Setup]
AppId={{8F5E3B4A-9B3E-4A3F-9E27-39E5A14E8C01}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\{#MyAppName}
UsePreviousAppDir=yes
UsePreviousTasks=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\src-tauri\icons\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName} {#MyAppVersion}
OutputDir=..\dist
OutputBaseFilename=Nox-Setup-{#MyAppVersion}-x64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no
RestartApplications=no

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "startmenu"; Description: "Добавить в меню Пуск"; GroupDescription: "Ярлыки:"; Flags: checkedonce
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"; GroupDescription: "Ярлыки:"; Flags: unchecked

[Files]
Source: "..\src-tauri\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\src-tauri\target\release\nox-cleanup.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\stage\engine\*"; DestDir: "{app}\engine"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\LICENSE"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\stage\third_party\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#MyAppName}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: startmenu
Name: "{autoprograms}\{#MyAppName}\Удалить {#MyAppName}"; Filename: "{uninstallexe}"; Tasks: startmenu
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Parameters: "--postinstall"; Description: "Запустить {#MyAppName}"; Flags: nowait postinstall skipifsilent shellexec

[UninstallDelete]
Type: files; Name: "{app}\{#MyInstallIdFile}"
Type: dirifempty; Name: "{autoprograms}\{#MyAppName}"

[Code]
const
  NOX_GENERIC_WRITE = $40000000;
  NOX_OPEN_EXISTING = 3;
  NOX_FLAG_OPEN_REPARSE = $00200000;
  NOX_ERR_SHARING = 32;
  NOX_ERR_LOCK = 33;
  NOX_PROCESS_TERMINATE = $0001;
  NOX_PROCESS_QUERY_LIMITED = $1000;
  NOX_SYNCHRONIZE = $00100000;
  NOX_UNINSTALL_KEY = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8F5E3B4A-9B3E-4A3F-9E27-39E5A14E8C01}_is1';

var
  IsExistingInstall: Boolean;
  InstalledVersion: string;

function WinCreateFile(lpFileName: string; dwDesiredAccess, dwShareMode: DWORD;
  lpSecurityAttributes: THandle; dwCreationDisposition, dwFlagsAndAttributes: DWORD;
  hTemplateFile: THandle): THandle; external 'CreateFileW@kernel32.dll stdcall';
function WinCloseHandle(hObject: THandle): BOOL; external 'CloseHandle@kernel32.dll stdcall';
function WinGetTickCount: DWORD; external 'GetTickCount@kernel32.dll stdcall';
function WinEnumProcesses(lpidProcess: AnsiString; cb: DWORD; var lpcbNeeded: DWORD): BOOL;
  external 'K32EnumProcesses@kernel32.dll stdcall';
function WinOpenProcess(dwDesiredAccess: DWORD; bInheritHandle: BOOL; dwProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WinQueryFullProcessImageName(hProcess: THandle; dwFlags: DWORD; lpExeName: string;
  var lpdwSize: DWORD): BOOL; external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function WinTerminateProcess(hProcess: THandle; uExitCode: UINT): BOOL;
  external 'TerminateProcess@kernel32.dll stdcall';
function WinWaitForSingleObject(hHandle: THandle; dwMilliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';

function IsInsideProgramFiles(const DirPath: string): Boolean;
var
  NormDir, NormPf: string;
begin
  NormDir := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(DirPath)));
  NormPf := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(ExpandConstant('{autopf}'))));
  Result := Copy(NormDir, 1, Length(NormPf) + 1) = NormPf + '\';
end;

procedure DetectExistingInstall();
var
  RegVersion, RegDir, DefaultExe: string;
begin
  IsExistingInstall := False;
  InstalledVersion := '';

  if RegQueryStringValue(HKEY_LOCAL_MACHINE, NOX_UNINSTALL_KEY, 'DisplayVersion', RegVersion) then begin
    IsExistingInstall := True;
    InstalledVersion := Trim(RegVersion);
  end;

  if RegQueryStringValue(HKEY_LOCAL_MACHINE, NOX_UNINSTALL_KEY, 'InstallLocation', RegDir) then begin
    RegDir := Trim(RegDir);
    if (RegDir <> '') and FileExists(AddBackslash(RegDir) + '{#MyAppExeName}') then
      IsExistingInstall := True;
  end;

  DefaultExe := ExpandConstant('{autopf}\{#MyAppName}\{#MyAppExeName}');
  if FileExists(DefaultExe) then
    IsExistingInstall := True;
end;

function IsExeBusy(const ExePath: string): Boolean;
var
  H: THandle;
  Err: Longint;
begin
  Result := False;
  if not FileExists(ExePath) then Exit;
  H := WinCreateFile(ExePath, NOX_GENERIC_WRITE, 0, 0, NOX_OPEN_EXISTING, NOX_FLAG_OPEN_REPARSE, 0);
  if (H = 0) or (DWORD(H) = $FFFFFFFF) then begin
    Err := DLLGetLastError;
    Result := (Err = NOX_ERR_SHARING) or (Err = NOX_ERR_LOCK);
    Exit;
  end;
  WinCloseHandle(H);
end;

function IsAppFilesBusy(const AppDir: string; var BusyPath: string): Boolean;
var
  BaseDir, Candidate: string;
begin
  Result := False;
  BusyPath := '';
  BaseDir := AddBackslash(AppDir);

  Candidate := BaseDir + '{#MyAppExeName}';
  if IsExeBusy(Candidate) then begin
    BusyPath := Candidate;
    Result := True;
    Exit;
  end;

  Candidate := BaseDir + 'engine\winws2.exe';
  if IsExeBusy(Candidate) then begin
    BusyPath := Candidate;
    Result := True;
    Exit;
  end;

  Candidate := BaseDir + 'engine\WinDivert.dll';
  if IsExeBusy(Candidate) then begin
    BusyPath := Candidate;
    Result := True;
    Exit;
  end;

  Candidate := BaseDir + 'engine\WinDivert64.sys';
  if IsExeBusy(Candidate) then begin
    BusyPath := Candidate;
    Result := True;
    Exit;
  end;
end;

procedure StopProcessByExactPath(const TargetExePath: string);
var
  TargetLower, ExeBuf, ProcPath: string;
  Buf: AnsiString;
  Needed, Count, I, Offset, Pid, Size: DWORD;
  H: THandle;
begin
  TargetLower := Lowercase(ExpandFileName(TargetExePath));
  SetLength(Buf, 2048 * 4);
  Needed := 0;
  if not WinEnumProcesses(Buf, 2048 * 4, Needed) then Exit;

  Count := Needed div 4;
  if Count > 2048 then Count := 2048;

  for I := 0 to Count - 1 do begin
    Offset := I * 4;
    Pid := DWORD(Ord(Buf[Offset + 1])) or
      (DWORD(Ord(Buf[Offset + 2])) shl 8) or
      (DWORD(Ord(Buf[Offset + 3])) shl 16) or
      (DWORD(Ord(Buf[Offset + 4])) shl 24);
    if Pid <= 4 then Continue;

    H := WinOpenProcess(NOX_PROCESS_QUERY_LIMITED or NOX_PROCESS_TERMINATE or NOX_SYNCHRONIZE, False, Pid);
    if H = 0 then Continue;
    try
      ExeBuf := StringOfChar(#0, 1024);
      Size := 1024;
      if WinQueryFullProcessImageName(H, 0, ExeBuf, Size) then begin
        if Size > 0 then begin
          ProcPath := Lowercase(ExpandFileName(Copy(ExeBuf, 1, Integer(Size))));
          if ProcPath = TargetLower then begin
            WinTerminateProcess(H, 0);
            WinWaitForSingleObject(H, 3000);
          end;
        end;
      end;
    finally
      WinCloseHandle(H);
    end;
  end;
end;

function IsNoxWinDivertDriver(const AppDir: string): Boolean;
var
  ImagePath, CleanPath, ExpectedPath: string;
begin
  Result := False;
  if not RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SYSTEM\CurrentControlSet\Services\WinDivert', 'ImagePath', ImagePath) then
    Exit;

  CleanPath := RemoveQuotes(Trim(ImagePath));
  if Copy(CleanPath, 1, 4) = '\??\' then
    Delete(CleanPath, 1, 4);
  CleanPath := RemoveQuotes(Trim(CleanPath));
  if CleanPath = '' then Exit;

  ExpectedPath := Lowercase(ExpandFileName(AddBackslash(AppDir) + 'engine\WinDivert64.sys'));
  Result := Lowercase(ExpandFileName(CleanPath)) = ExpectedPath;
end;

function StopNoxWinDivertDriver(const AppDir: string): Boolean;
var
  Code: Integer;
begin
  Result := True;
  if not IsNoxWinDivertDriver(AppDir) then Exit;
  Code := -1;
  if not Exec(ExpandConstant('{sys}\sc.exe'), 'stop WinDivert', '', SW_HIDE, ewWaitUntilTerminated, Code) then begin
    Result := False;
    Exit;
  end;
  // 0 = OK, 1060 = служба не установлена, 1062 = служба уже остановлена.
  Result := (Code = 0) or (Code = 1060) or (Code = 1062);
end;

function DeleteNoxWinDivertDriver(const AppDir: string; var ErrCode: Integer): Boolean;
begin
  Result := True;
  ErrCode := 0;
  if not IsNoxWinDivertDriver(AppDir) then Exit;
  ErrCode := -1;
  if not Exec(ExpandConstant('{sys}\sc.exe'), 'delete WinDivert', '', SW_HIDE, ewWaitUntilTerminated, ErrCode) then begin
    Result := False;
    Exit;
  end;
  // 0 = OK, 1060 = служба отсутствует, 1072 = служба уже помечена на удаление.
  Result := (ErrCode = 0) or (ErrCode = 1060) or (ErrCode = 1072);
end;

function StopAndEnsureNoxNotBusy(const AppDir: string; IsUninstall: Boolean): Boolean;
var
  SilentMode: Boolean;
  BusyPath, WarnText: string;
  Attempt: Integer;
  DriverStopped: Boolean;
begin
  Result := True;
  if not IsAppFilesBusy(AppDir, BusyPath) then Exit;

  if IsUninstall then SilentMode := UninstallSilent else SilentMode := WizardSilent;
  if not SilentMode then begin
    if IsUninstall then
      WarnText := 'Nox или его фоновый драйвер (WinDivert) сейчас активны.' + #13#10 + #13#10 +
        'Деинсталлятор автоматически закроет запущенный Nox и остановит фоновый драйвер перед удалением.' + #13#10 + #13#10 +
        'Продолжить?'
    else
      WarnText := 'Nox или его фоновый драйвер (WinDivert) сейчас активны.' + #13#10 + #13#10 +
        'Установщик автоматически закроет запущенный Nox и остановит фоновый драйвер для обновления файлов. Ваши настройки сохранятся.' + #13#10 + #13#10 +
        'Продолжить?';

    if MsgBox(WarnText, mbInformation, MB_OKCANCEL) = IDCANCEL then begin
      Result := False;
      Exit;
    end;
  end;

  while IsAppFilesBusy(AppDir, BusyPath) do begin
    StopProcessByExactPath(AddBackslash(AppDir) + '{#MyAppExeName}');
    StopProcessByExactPath(AddBackslash(AppDir) + 'engine\winws2.exe');
    Sleep(150);
    DriverStopped := StopNoxWinDivertDriver(AppDir);

    for Attempt := 1 to 25 do begin
      if not IsAppFilesBusy(AppDir, BusyPath) then Exit;
      Sleep(200);
    end;

    if not IsAppFilesBusy(AppDir, BusyPath) then Exit;
    if SilentMode then begin Result := False; Exit; end;

    if not DriverStopped then
      WarnText := 'Не удалось остановить собственную службу WinDivert. '
    else
      WarnText := '';

    if MsgBox('Файл ' + BusyPath + ' всё ещё занят.' + #13#10 + #13#10 +
      WarnText + 'Не удалось автоматически освободить файл. Закройте Nox или сторонние копии winws2 / zapret и нажмите «Повтор».',
      mbConfirmation, MB_RETRYCANCEL) = IDCANCEL then begin
      Result := False;
      Exit;
    end;
  end;
end;

function InitializeSetup(): Boolean;
begin
  DetectExistingInstall();
  Result := True;
end;

procedure InitializeWizard();
begin
  if not IsExistingInstall then Exit;

  WizardForm.Caption := 'Обновление {#MyAppName} {#MyAppVersion}';
  if InstalledVersion = '{#MyAppVersion}' then begin
    WizardForm.WelcomeLabel1.Caption := 'Обновление / переустановка {#MyAppName} {#MyAppVersion}';
    WizardForm.WelcomeLabel2.Caption :=
      'На этом компьютере уже установлен {#MyAppName} ' + InstalledVersion + '.' + #13#10 + #13#10 +
      'Мастер автоматически закроет запущенный {#MyAppName}, обновит файлы программы и сохранит все ваши настройки и стратегию ALT.';
  end else if InstalledVersion <> '' then begin
    WizardForm.WelcomeLabel1.Caption := 'Обновление {#MyAppName} до версии {#MyAppVersion}';
    WizardForm.WelcomeLabel2.Caption :=
      'Обнаружена установленная версия {#MyAppName} ' + InstalledVersion + '.' + #13#10 + #13#10 +
      'Мастер автоматически закроет запущенный {#MyAppName}, обновит файлы программы до {#MyAppVersion} и сохранит все ваши настройки и стратегию ALT.';
  end else begin
    WizardForm.WelcomeLabel1.Caption := 'Обновление {#MyAppName} до версии {#MyAppVersion}';
    WizardForm.WelcomeLabel2.Caption :=
      'Обнаружена установленная копия {#MyAppName}.' + #13#10 + #13#10 +
      'Мастер автоматически закроет запущенный {#MyAppName}, обновит файлы программы и сохранит все ваши настройки и стратегию ALT.';
  end;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := IsExistingInstall and (PageID = wpLicense);
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if not IsExistingInstall then Exit;

  if CurPageID = wpReady then
    WizardForm.NextButton.Caption := 'Обновить'
  else if CurPageID = wpFinished then begin
    WizardForm.FinishedHeadingLabel.Caption := 'Обновление {#MyAppName} завершено';
    WizardForm.FinishedLabel.Caption := '{#MyAppName} обновлён до версии {#MyAppVersion}. Ваши настройки сохранены.';
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): string;
var
  AppDir: string;
begin
  Result := '';
  AppDir := ExpandConstant('{app}');
  if not IsInsideProgramFiles(AppDir) then begin
    Result := 'Установка Nox разрешена только внутри Program Files (' + ExpandConstant('{autopf}') + ').';
    Exit;
  end;
  if not StopAndEnsureNoxNotBusy(AppDir, False) then
    Result := 'Обновление отменено: не удалось освободить файлы Nox. Закройте программу через системный трей и повторите попытку.';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  IdPath, NewId: string;
  Payload, ReadBack: AnsiString;
begin
  if CurStep <> ssPostInstall then Exit;
  IdPath := ExpandConstant('{app}\{#MyInstallIdFile}');
  NewId := GetDateTimeString('yyyymmdd-hhnnss', #0, #0) + '-' +
    IntToStr(Integer(WinGetTickCount and $7FFFFFFF)) + '-' + IntToStr(Random(1000000000));
  Payload := AnsiString(NewId);
  if (not SaveStringToFile(IdPath, Payload, False)) or
     (not LoadStringFromFile(IdPath, ReadBack)) or (ReadBack <> Payload) then
    RaiseException('Не удалось записать или проверить ' + IdPath);
end;

function InitializeUninstall(): Boolean;
begin
  Result := StopAndEnsureNoxNotBusy(ExpandConstant('{app}'), True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  CleanupExe, SchtasksExe, PsExe, AppDir: string;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then Exit;
  AppDir := ExpandConstant('{app}');

  if not StopNoxWinDivertDriver(AppDir) then
    SuppressibleMsgBox('Не удалось остановить службу WinDivert, принадлежащую Nox.', mbError, MB_OK, IDOK);

  if not DeleteNoxWinDivertDriver(AppDir, Code) then
    SuppressibleMsgBox('Не удалось удалить службу WinDivert, принадлежащую Nox (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);

  CleanupExe := ExpandConstant('{app}\nox-cleanup.exe');
  Code := -1;
  if (not Exec(CleanupExe, '', '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
    SuppressibleMsgBox('Ошибка очистки данных Nox (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);

  SchtasksExe := ExpandConstant('{sys}\schtasks.exe');
  if Exec(SchtasksExe, '/Query /TN "{#MyTaskName}"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    if (not Exec(SchtasksExe, '/Delete /TN "{#MyTaskName}" /F', '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      SuppressibleMsgBox('Не удалось удалить задачу {#MyTaskName} (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);

  // Удаляем все пользовательские задачи автозагрузки NoxAutostart-<hash>, созданные Nox 0.2.7+.
  PsExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  if FileExists(PsExe) then begin
    Code := -1;
    if (not Exec(PsExe, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "Get-ScheduledTask -TaskName ''{#MyTaskName}-*'' -ErrorAction SilentlyContinue | Unregister-ScheduledTask -Confirm:$false -ErrorAction Stop"', '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      SuppressibleMsgBox('Не удалось удалить пользовательские задачи автозагрузки {#MyTaskName}-* (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);
  end;
end;
