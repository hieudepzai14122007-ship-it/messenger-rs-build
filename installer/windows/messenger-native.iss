; Windows installer for messenger-native (Inno Setup 6).
;
; Installs for the current user only (no administrator prompt) into
; %LOCALAPPDATA%\Programs\Messenger Native: a folder the user can write to,
; so the app's own updater can replace messenger-native.exe later.
;
; Built by CI:  iscc /DBuild=<number> installer\windows\messenger-native.iss
; Output:       target\installer\messenger-native-setup-x86_64.exe
;
; Uninstalling removes the app, not your data (%LOCALAPPDATA%\messenger-native:
; the saved session, encrypted chat keys and messages, the cache). Use the
; app's "Log out" first to delete those.

#ifndef Build
  #define Build "0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\x86_64-pc-windows-msvc\release\messenger-native.exe"
#endif

#define AppName "Messenger Native"
#define ExeName "messenger-native.exe"

[Setup]
; Never change AppId: Windows matches installs, upgrades and the uninstaller by it.
AppId={{58B94061-5120-4521-AE7C-76F7EC2386AD}
AppName={#AppName}
AppVersion=build {#Build}
AppVerName={#AppName} (build {#Build})
AppPublisher=messenger-native contributors
AppPublisherURL=https://github.com/hieudepzai14122007-ship-it/messenger-rs-build
AppSupportURL=https://github.com/hieudepzai14122007-ship-it/messenger-rs-build/issues
AppUpdatesURL=https://github.com/hieudepzai14122007-ship-it/messenger-rs-build/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\..\target\installer
OutputBaseFilename=messenger-native-setup-x86_64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#ExeName}
UninstallDisplayName={#AppName}
; Close a running copy before replacing it (reinstalling over an older build).
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "{#ExeName}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; The AppUserModelID ties the shortcuts to the app's notifications and taskbar
; button: keep it equal to APP_USER_MODEL_ID in src/desktop/badge.rs.
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#ExeName}"; AppUserModelID: "MessengerNative.App"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#ExeName}"; Tasks: desktopicon; AppUserModelID: "MessengerNative.App"

[Registry]
; Values the app writes itself (start with the computer; its name in notifications),
; removed with it. ValueType none writes no value.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "{#AppName}"; Flags: uninsdeletevalue dontcreatekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\MessengerNative.App"; ValueType: none; Flags: uninsdeletekey

[Run]
Filename: "{app}\{#ExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What the updater leaves next to the app.
Type: files; Name: "{app}\messenger-native.old"
Type: files; Name: "{app}\.messenger-native.update"
