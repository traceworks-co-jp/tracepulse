#ifndef MyAppVersion
  #error MyAppVersion must be supplied
#endif
#ifndef SourceExe
  #error SourceExe must be supplied
#endif
#ifndef OutputDir
  #error OutputDir must be supplied
#endif
#ifndef OutputName
  #error OutputName must be supplied
#endif

[Setup]
AppId={{44AF5124-A0CB-4CA4-86D1-9E5E45A8D529}
AppName=TracePulse Community
AppVersion={#MyAppVersion}
AppPublisher=TracePulse
DefaultDirName={autopf}\TracePulse Community
DefaultGroupName=TracePulse Community
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
LicenseFile=..\..\LICENSE-APACHE
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableWelcomePage=no
UninstallDisplayIcon={app}\tracepulse.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[CustomMessages]
english.FirewallTask=Allow inbound flow traffic through Windows Defender Firewall (UDP 2055, 4739, 6343)
japanese.FirewallTask=Windows Defender ファイアウォールでフロー受信を許可する (UDP 2055、4739、6343)
english.OpenUI=Open TracePulse Web UI
japanese.OpenUI=TracePulse Web UI を開く
english.RunningEnterprise=TracePulse Enterprise or a legacy TracePulse service is running. Stop it before installing Community. No files have been changed.
japanese.RunningEnterprise=TracePulse Enterprise または旧 TracePulse サービスが実行中です。Community のインストール前に停止してください。ファイルは変更されていません。
english.ServiceFailure=Unable to check or stop the existing service. No files have been changed.
japanese.ServiceFailure=既存サービスの確認または停止に失敗しました。ファイルは変更されていません。
english.DataNotice=Monitoring data and configuration are retained in ProgramData\TracePulse on uninstall. The Web UI is local-only and does not require a password.
japanese.DataNotice=アンインストール時も監視データと設定は ProgramData\TracePulse に保持されます。Web UI はローカル専用でパスワードは不要です。

[Tasks]
Name: "firewall"; Description: "{cm:FirewallTask}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\THIRD_PARTY_LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion
#if FileExists(AddBackslash(SourcePath) + "..\..\third-party-notices\THIRD_PARTY_NOTICES.txt")
Source: "..\..\third-party-notices\THIRD_PARTY_NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
#endif
Source: "config.toml"; DestDir: "{commonappdata}\TracePulse"; Flags: onlyifdoesntexist uninsneveruninstall
Source: "firewall.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{cm:OpenUI}"; Filename: "{app}\tracepulse.exe"; Parameters: "--open-web-ui"; WorkingDir: "{app}"

[Registry]
Root: HKLM; Subkey: "Software\TracePulse\Community"; ValueType: dword; ValueName: "WebPort"; ValueData: "8080"; Flags: createvalueifdoesntexist uninsdeletevalue

[Run]
Filename: "{app}\tracepulse.exe"; Parameters: "--open-web-ui"; Description: "{cm:OpenUI}"; Flags: postinstall nowait skipifsilent runasoriginaluser

[Code]
function RunProcess(FileName, Arguments: String; var ExitCode: Integer): Boolean;
begin
  Result := Exec(FileName, Arguments, '', SW_HIDE, ewWaitUntilTerminated, ExitCode);
end;

function PowerShell: String;
begin
  Result := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
end;

function ServiceStopped(Name: String; var Stopped: Boolean): Boolean;
var
  ExitCode: Integer;
  Arguments: String;
begin
  Arguments := '-NoProfile -NonInteractive -Command "$s = Get-Service -ErrorAction Stop | Where-Object { $_.Name -eq ''' + Name + ''' }; if ($null -eq $s -or $s.Status -eq ''Stopped'') { exit 0 } else { exit 2 }"';
  Result := RunProcess(PowerShell, Arguments, ExitCode) and ((ExitCode = 0) or (ExitCode = 2));
  Stopped := Result and (ExitCode = 0);
end;

function ServiceRunning(Name: String; var Running: Boolean): Boolean;
var
  ExitCode: Integer;
  Arguments: String;
begin
  Arguments := '-NoProfile -NonInteractive -Command "$s = Get-Service -ErrorAction Stop | Where-Object { $_.Name -eq ''' + Name + ''' }; if ($null -ne $s -and $s.Status -eq ''Running'') { exit 0 } else { exit 2 }"';
  Result := RunProcess(PowerShell, Arguments, ExitCode) and ((ExitCode = 0) or (ExitCode = 2));
  Running := Result and (ExitCode = 0);
end;

function StopCommunity: Boolean;
var
  ExitCode, Attempt: Integer;
  Stopped: Boolean;
begin
  Result := False;
  if not ServiceStopped('TracePulse Community', Stopped) then Exit;
  if Stopped then begin Result := True; Exit; end;
  if not RunProcess(ExpandConstant('{sys}\sc.exe'), 'stop "TracePulse Community"', ExitCode) then Exit;
  if (ExitCode <> 0) and (ExitCode <> 1061) and (ExitCode <> 1062) then Exit;
  for Attempt := 1 to 60 do begin
    Sleep(1000);
    if not ServiceStopped('TracePulse Community', Stopped) then Exit;
    if Stopped then begin Result := True; Exit; end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Stopped: Boolean;
  ImagePath: String;
begin
  Result := ExpandConstant('{cm:ServiceFailure}');
  if not ServiceStopped('TracePulse Enterprise', Stopped) then Exit;
  if not Stopped then begin Result := ExpandConstant('{cm:RunningEnterprise}'); Exit; end;
  if not ServiceStopped('TracePulse', Stopped) then Exit;
  if not Stopped then begin Result := ExpandConstant('{cm:RunningEnterprise}'); Exit; end;
  if RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\TracePulse Community') then begin
    if not RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Services\TracePulse Community', 'ImagePath', ImagePath) then Exit;
    if Lowercase(Trim(ImagePath)) <> Lowercase('"' + ExpandConstant('{app}\tracepulse.exe') + '" --service') then begin
      Result := 'An existing TracePulse Community service belongs to a different installation. Remove it before proceeding.';
      Exit;
    end;
  end;
  if not StopCommunity then Exit;
  Result := '';
end;

procedure Checked(FileName, Arguments, Description: String);
var
  ExitCode: Integer;
begin
  if not RunProcess(FileName, Arguments, ExitCode) then
    RaiseException(Description + ': could not start');
  if ExitCode <> 0 then
    RaiseException(Description + ': exit code ' + IntToStr(ExitCode));
end;

procedure Firewall(Action: String);
begin
  Checked(PowerShell, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' +
    ExpandConstant('{app}\firewall.ps1') + '" -Action ' + Action + ' -Program "' +
    ExpandConstant('{app}\tracepulse.exe') + '"', 'Firewall configuration');
end;

function FirewallOwned: Boolean;
var
  Value: Cardinal;
begin
  Result := RegQueryDWordValue(HKLM, 'Software\TracePulse\Community', 'FirewallCreated', Value) and (Value = 1);
end;

procedure RemoveOwnedFirewall;
begin
  if FirewallOwned then begin
    Firewall('Remove');
    if not RegDeleteValue(HKLM, 'Software\TracePulse\Community', 'FirewallCreated') then
      RaiseException('Could not update the firewall installation state.');
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  DataDir, ScExe, Exe, ImagePath: String;
  Stopped, Running: Boolean;
  Attempt: Integer;
begin
  DataDir := ExpandConstant('{commonappdata}\TracePulse');
  ScExe := ExpandConstant('{sys}\sc.exe');
  Exe := ExpandConstant('{app}\tracepulse.exe');
  if CurStep = ssInstall then begin
    if not DirExists(DataDir) then begin
      if not ForceDirectories(DataDir) then RaiseException('Could not create the data directory.');
      Checked(ExpandConstant('{sys}\icacls.exe'), '"' + DataDir + '" /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"', 'Protecting the data directory');
    end;
  end;
  if CurStep <> ssPostInstall then Exit;
  RemoveOwnedFirewall;
  if WizardIsTaskSelected('firewall') then begin
    if not RegWriteDWordValue(HKLM, 'Software\TracePulse\Community', 'FirewallCreated', 1) then
      RaiseException('Could not record the firewall installation state.');
    Firewall('Install');
  end;
  if RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Services\TracePulse Community', 'ImagePath', ImagePath) then
    Checked(ScExe, 'config "TracePulse Community" binPath= "\"' + Exe + '\" --service" start= auto obj= LocalSystem', 'Updating service')
  else
    Checked(ScExe, 'create "TracePulse Community" binPath= "\"' + Exe + '\" --service" start= auto obj= LocalSystem DisplayName= "TracePulse Community"', 'Registering service');
  Checked(ScExe, 'start "TracePulse Community"', 'Starting service');
  for Attempt := 1 to 120 do begin
    if not ServiceRunning('TracePulse Community', Running) then RaiseException('Could not query service status.');
    if Running then Exit;
    if not ServiceStopped('TracePulse Community', Stopped) then RaiseException('Could not query service status.');
    if Stopped then RaiseException('Service failed to start. See ProgramData\TracePulse\service.log.');
    Sleep(1000);
  end;
  RaiseException('Timed out waiting for the service to start. See ProgramData\TracePulse\service.log.');
end;

function InitializeUninstall: Boolean;
var
  ExitCode: Integer;
  ImagePath: String;
begin
  Result := False;
  if RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\TracePulse Community') then begin
    if not RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Services\TracePulse Community', 'ImagePath', ImagePath) then begin
      MsgBox('Could not read the service configuration. Uninstallation has been cancelled.', mbError, MB_OK);
      Exit;
    end;
    if Lowercase(Trim(ImagePath)) <> Lowercase('"' + ExpandConstant('{app}\tracepulse.exe') + '" --service') then begin
      MsgBox('The service belongs to another installation. Uninstallation has been cancelled.', mbError, MB_OK);
      Exit;
    end;
    if not StopCommunity then begin
      MsgBox('Could not stop the service. Uninstallation has been cancelled.', mbError, MB_OK);
      Exit;
    end;
    if not RunProcess(ExpandConstant('{sys}\sc.exe'), 'delete "TracePulse Community"', ExitCode) or (ExitCode <> 0) then begin
      MsgBox('Could not delete the service. Uninstallation has been cancelled.', mbError, MB_OK);
      Exit;
    end;
  end;
  RemoveOwnedFirewall;
  Result := True;
end;

procedure InitializeWizard;
begin
  WizardForm.WelcomeLabel2.Caption := WizardForm.WelcomeLabel2.Caption + #13#10#13#10 + ExpandConstant('{cm:DataNotice}');
end;
