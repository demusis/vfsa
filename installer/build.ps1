# Compila o VFSA em modo release e gera o instalador em dist\.
# Requer Rust e Inno Setup 6.
$ErrorActionPreference = 'Stop'
$raiz = Split-Path -Parent $PSScriptRoot
# Artefatos de compilação fora do Google Drive.
$env:CARGO_TARGET_DIR = Join-Path $env:USERPROFILE '.cargo-target\vfsa'
Push-Location $raiz
try {
    cargo build --release --workspace
    if ($LASTEXITCODE -ne 0) { throw 'Falha na compilação.' }
} finally { Pop-Location }
# A DLL do MediaInfo empacotada tem de ser exatamente a registrada em
# third_party\mediainfo\LEIA-ME.md.
$dll = Join-Path $raiz 'third_party\mediainfo\MediaInfo.dll'
$esperado = '8AA4687977E8624DC78504D83C51BEC9FC6CA6A1DF01444FB51D0B61F4C8B29C'
if ((Get-FileHash $dll -Algorithm SHA256).Hash -ne $esperado) { throw 'MediaInfo.dll difere do SHA-256 registrado.' }
$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 (ISCC.exe) não encontrado.' }
$saida = Join-Path $env:CARGO_TARGET_DIR 'dist'
& $iscc "/DBinDir=$env:CARGO_TARGET_DIR\release" "/DOutDir=$saida" (Join-Path $PSScriptRoot 'vfsa.iss')
if ($LASTEXITCODE -ne 0) { throw 'Falha ao gerar o instalador.' }
# Copia para dist\ do projeto e confere que a cópia é idêntica.
$dist = Join-Path $raiz 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
Get-ChildItem $saida -Filter '*-setup.exe' | ForEach-Object {
    Copy-Item $_.FullName $dist -Force
    $a = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
    $b = (Get-FileHash (Join-Path $dist $_.Name) -Algorithm SHA256).Hash
    if ($a -ne $b) { throw "A cópia de $($_.Name) em dist difere do original." }
    "Instalador: $(Join-Path $dist $_.Name)  SHA-256: $a"
}
