; Instalador do VFSA (Inno Setup 6). Gerar com installer\build.ps1.
#define AppVersion "0.2.0"
#ifndef BinDir
  #define BinDir "..\target\release"
#endif
; Gerado no disco local e copiado depois para dist\: gravado direto no Google
; Drive, o instalador saiu corrompido.
#ifndef OutDir
  #define OutDir "..\target\dist"
#endif

[Setup]
AppId={{6B0E5C1E-7C0B-4F6B-9E0C-5A2D5B7F3A11}
AppName=VFSA
AppVersion={#AppVersion}
AppVerName=VFSA {#AppVersion}
AppPublisher=VFSA
DefaultDirName={autopf}\VFSA
DefaultGroupName=VFSA
DisableProgramGroupPage=yes
; Instala só para o usuário atual sem pedir administrador; o diálogo inicial
; permite escolher instalação para todos os usuários.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutDir}
OutputBaseFilename=vfsa-{#AppVersion}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\vfsa.ico
UninstallDisplayIcon={app}\vfsa-gui.exe

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na área de trabalho"; Flags: unchecked
Name: "contextmenu"; Description: "Adicionar ""Abrir com VFSA"" ao menu de contexto dos arquivos"; Flags: unchecked

[Files]
Source: "{#BinDir}\vfsa-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\vfsa.exe"; DestDir: "{app}"; Flags: ignoreversion
; MediaInfoLib oficial: precisa ficar na mesma pasta dos executáveis.
Source: "..\third_party\mediainfo\MediaInfo.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\third_party\mediainfo\License.html"; DestDir: "{app}"; DestName: "MediaInfo-License.html"; Flags: ignoreversion
Source: "..\THIRD_PARTY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\VFSA"; Filename: "{app}\vfsa-gui.exe"
Name: "{autodesktop}\VFSA"; Filename: "{app}\vfsa-gui.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\*\shell\VFSA"; ValueType: string; ValueData: "Abrir com VFSA"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\VFSA"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\vfsa-gui.exe"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\*\shell\VFSA\command"; ValueType: string; ValueData: """{app}\vfsa-gui.exe"" ""%1"""; Tasks: contextmenu

[Run]
Filename: "{app}\vfsa-gui.exe"; Description: "Abrir o VFSA"; Flags: nowait postinstall skipifsilent
