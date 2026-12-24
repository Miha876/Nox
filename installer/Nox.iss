; Установщик Nox v0.2.1 (Inno Setup 6, Windows 10/11 x64)
; Рекомендуется сохранять в UTF-8 с BOM при сборке на системах с не-кириллической кодовой страницей.

#define MyAppName "Nox"
#define MyAppVersion "0.2.1"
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

function WinCreateFile(lpFileName: string; dwDesiredAccess, dwShareMode: DWORD;
  lpSecurityAttributes: THandle; dwCreationDisposition, dwFlagsAndAttributes: DWORD;
  hTemplateFile: THandle): THandle; external 'CreateFileW@kernel32.dll stdcall';
function WinCloseHandle(hObject: THandle): LongBool; external 'CloseHandle@kernel32.dll stdcall';
function WinGetTickCount: DWORD; external 'GetTickCount@kernel32.dll stdcall';

function IsInsideProgramFiles(const DirPath: string): Boolean;
var
  NormDir, NormPf: string;
begin
  NormDir := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(DirPath)));
  NormPf := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(ExpandConstant('{autopf}'))));
  Result := Copy(NormDir, 1, Length(NormPf) + 1) = NormPf + '\';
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

function EnsureNoxNotBusy(const ExePath: string; IsUninstall: Boolean): Boolean;
var
  SilentMode: Boolean;
begin
  Result := True;
  if IsUninstall then SilentMode := UninstallSilent else SilentMode := WizardSilent;
  while IsExeBusy(ExePath) do begin
    if SilentMode then begin Result := False; Exit; end;
    if MsgBox('Файл ' + ExePath + ' занят процессом Nox.' + #13#10 + #13#10 +
      'Закройте Nox через системный трей (пункт «Выход») и нажмите «Повтор».',
      mbConfirmation, MB_RETRYCANCEL) = IDCANCEL then begin
      Result := False;
      Exit;
    end;
  end;
end;

function InitializeSetup(): Boolean;
begin
  Result := EnsureNoxNotBusy(ExpandConstant('{autopf}\{#MyAppName}\{#MyAppExeName}'), False);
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
  if not EnsureNoxNotBusy(AddBackslash(AppDir) + '{#MyAppExeName}', False) then
    Result := 'Установка отменена: закройте Nox через системный трей и повторите попытку.';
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
  Result := EnsureNoxNotBusy(ExpandConstant('{app}\{#MyAppExeName}'), True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  CleanupExe, SchtasksExe: string;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then Exit;
  CleanupExe := ExpandConstant('{app}\nox-cleanup.exe');
  Code := -1;
  if (not Exec(CleanupExe, '', '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
    SuppressibleMsgBox('Ошибка очистки данных Nox (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);
  SchtasksExe := ExpandConstant('{sys}\schtasks.exe');
  if Exec(SchtasksExe, '/Query /TN "{#MyTaskName}"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    if (not Exec(SchtasksExe, '/Delete /TN "{#MyTaskName}" /F', '', SW_HIDE, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      SuppressibleMsgBox('Не удалось удалить задачу {#MyTaskName} (код ' + IntToStr(Code) + ').', mbError, MB_OK, IDOK);
end;
