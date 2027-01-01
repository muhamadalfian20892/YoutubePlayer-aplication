; Tunevia Inno Setup 6 Installer Script
; Compiles cleanly with Inno Setup 6.2.2+ (uses x64compatible on 6.3+ and x64 on 6.2.x).
; Default paths assume this file lives in installer\Tunevia.iss.

#ifndef AppVersion
  #define AppVersion "2.1.0"
#endif

#ifndef StageDir
  #define StageDir "..\dist\release_stage\Tunevia"
#endif

#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#if VER >= 0x06030000
  #define ArchMode "x64compatible"
#else
  #define ArchMode "x64"
#endif

[Setup]
AppId={{8E9A3F42-5C1D-4B7A-9F2E-6A1B4C8D0E2F}
AppName=Tunevia
AppVersion={#AppVersion}
AppVerName=Tunevia {#AppVersion}
AppPublisherURL=https://github.com/muhamadalfian20892/YoutubePlayer-aplication
AppSupportURL=https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues
AppUpdatesURL=https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases
DefaultDirName={autopf}\Tunevia
DefaultGroupName=Tunevia
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchMode}
ArchitecturesInstallIn64BitMode={#ArchMode}
CloseApplications=yes
RestartApplications=yes
DisableProgramGroupPage=yes
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=Tunevia-v{#AppVersion}-Setup
UninstallDisplayIcon={app}\Tunevia.exe
UninstallDisplayName=Tunevia

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[InstallDelete]
; Remove legacy 1.7.5 PyInstaller _internal directory on upgrade.
; User data in %APPDATA%\tunevia and portable files (portable.dat, data\, cookies.txt) are untouched.
Type: filesandordirs; Name: "{app}\_internal"
; The changelogs are in the docs folder since 2.1.0.
Type: files; Name: "{app}\changelog\en.txt"
Type: dirifempty; Name: "{app}\changelog"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Tunevia"; Filename: "{app}\Tunevia.exe"
Name: "{group}\Uninstall Tunevia"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Tunevia"; Filename: "{app}\Tunevia.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Tunevia.exe"; Description: "Launch Tunevia"; Flags: nowait postinstall skipifsilent
