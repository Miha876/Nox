; Установщик Nox v0.1.0 (Inno Setup 6, Windows 10/11 x64)
; Рекомендуется сохранять в UTF-8 с BOM при сборке на системах с не-кириллической кодовой страницей.

#define MyAppName "Nox"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Miha876"
#define MyAppURL "https://github.com/Miha876/Nox"
#define MyAppExeName "Nox.exe"
#define MyTaskName "NoxAutostart"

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
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "startmenu"; Description: "Добавить в меню Пуск"; GroupDescription: "Ярлыки:"; Flags: checkedonce
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"; GroupDescription: "Ярлыки:"; Flags: unchecked

[Files]
Source: "..\src-tauri\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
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
Filename: "{app}\{#MyAppExeName}"; Description: "Запустить {#MyAppName}"; Flags: nowait postinstall skipifsilent shellexec

[UninstallRun]
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN {#MyTaskName} /F"; Flags: runhidden; RunOnceId: "RemoveNoxAutostartTask"

[UninstallDelete]
Type: files; Name: "{localappdata}\{#MyAppName}\settings.json"
Type: files; Name: "{localappdata}\{#MyAppName}\settings.json.tmp"
Type: dirifempty; Name: "{localappdata}\{#MyAppName}"
Type: dirifempty; Name: "{autoprograms}\{#MyAppName}"

[Code]
function IsPathInsideProgramFiles(const DirPath: string): Boolean;
var
  NormDir: string;
  NormPf: string;
begin
  NormDir := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(DirPath)));
  NormPf := Lowercase(RemoveBackslashUnlessRoot(ExpandFileName(ExpandConstant('{autopf}'))));
  Result := (Copy(NormDir, 1, Length(NormPf) + 1) = NormPf + '\');
end;

function PrepareToInstall(var NeedsRestart: Boolean): string;
begin
  Result := '';
  if not IsPathInsideProgramFiles(ExpandConstant('{app}')) then
  begin
    Result := 'Установка Nox разрешена только внутри каталога Program Files (' +
      ExpandConstant('{autopf}') + ').';
  end;
end;
