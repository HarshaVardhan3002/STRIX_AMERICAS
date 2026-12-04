# Prepares a native Windows checkout (setup.sh's counterpart; docs/WINDOWS.md).
#   .\setup.ps1                 tools, dlls and project
#   .\setup.ps1 fsr4            FidelityFX upscaler and frame generation DLLs
# Steps: tools (checks Rust and the Visual Studio build tools), dlls (the
# DirectX shader compiler's dxcompiler.dll and dxil.dll), project (builds),
# fsr4. Wine, Mesa, vkd3d-proton and the cross-compiling SDK are not
# needed: Windows has its own Direct3D 12 and graphics driver.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Windows PowerShell downloads crawl with the progress bar
. (Join-Path $PSScriptRoot 'tools\env.ps1')
$deps = Join-Path $root 'deps'

$DXC = 'https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.9.2609/dxc_2026_09_29.zip', 'ad31b1fc8443175d204f77a611fdb3ef2ec42759bdc2f1167368de24a4a7e7f1'
$FSR4 = 'https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_dx12.dll', 'aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace'
$FSR4_FG = 'https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll', 'e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6'

function Test-Sum([string]$Path, [string]$Sum) {
    (Test-Path -LiteralPath $Path) -and ((Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash -eq $Sum.ToUpperInvariant())
}

# Downloads $Url to $To unless it is there already with the sum expected.
function Get-Checked([string]$Url, [string]$Sum, [string]$To) {
    if (Test-Sum $To $Sum) { return }
    New-Item -ItemType Directory -Force (Split-Path $To) | Out-Null
    Write-Host "fetching $(Split-Path -Leaf $To)"
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    for ($try = 1; ; $try++) {
        try { Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile "$To.part"; break }
        catch { if ($try -ge 3) { throw } }
    }
    if (-not (Test-Sum "$To.part" $Sum)) {
        Remove-Item -Force "$To.part"
        throw "$Url is not the file expected"
    }
    Move-Item -Force "$To.part" $To
}

function Step-Tools {
    $missing = @()
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $missing += 'Rust: https://rustup.rs (rustup-init.exe; rust-toolchain.toml picks the version)'
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vc = $null
    if (Test-Path $vswhere) {
        $vc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    if (-not $vc) {
        $missing += 'Visual Studio Build Tools with "Desktop development with C++" (the MSVC linker and the Windows SDK)'
    }
    $build = [Environment]::OSVersion.Version.Build
    if ($build -lt 17134) {
        $missing += "Windows 10 version 1803 or later (placeholders for the title's pages); this is build $build"
    }
    if ($missing.Count -gt 0) {
        Write-Host 'missing:'
        $missing | ForEach-Object { Write-Host "  $_" }
        exit 1
    }
}

function Step-Dlls {
    $dir = Join-Path $deps 'dxc'
    if (Test-Path (Join-Path $dir 'dxil.dll')) { return }
    $zip = Join-Path $deps 'dxc.zip'
    Get-Checked $DXC[0] $DXC[1] $zip
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Force $dir | Out-Null
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($entry in $archive.Entries) {
            if ($entry.FullName -match '^bin[\\/]x64[\\/](dxcompiler|dxil)\.dll$') {
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $dir $entry.Name), $true)
            }
        }
    } finally { $archive.Dispose() }
    Remove-Item -Force $zip
    if (-not (Test-Path (Join-Path $dir 'dxil.dll'))) { throw "$($DXC[0]) has no bin/x64/dxil.dll" }
}

# The upscaler takes FSR 4 from the graphics driver where the driver offers
# it for the card, and FSR 3.1 otherwise.
function Step-Fsr4 {
    Get-Checked $FSR4[0] $FSR4[1] (Join-Path $deps 'fsr4\amd_fidelityfx_upscaler_dx12.dll')
    Get-Checked $FSR4_FG[0] $FSR4_FG[1] (Join-Path $deps 'fsr4\amd_fidelityfx_framegeneration_dx12.dll')
}

function Step-Project {
    Write-Host 'building project'
    & (Join-Path $root 'build.ps1')
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$steps = @($args | ForEach-Object { [string]$_ })
if ($steps.Count -eq 0) { $steps = 'tools', 'dlls', 'project' }
foreach ($step in $steps) {
    if ($step -notin 'tools', 'dlls', 'project', 'fsr4') {
        Write-Host 'usage: setup.ps1 [tools|dlls|project|fsr4]...'
        exit 1
    }
}
New-Item -ItemType Directory -Force $deps | Out-Null
if ($steps -notcontains 'tools') { Step-Tools }
foreach ($step in $steps) {
    switch ($step) {
        'tools' { Step-Tools }
        'dlls' { Step-Dlls }
        'project' { Step-Project }
        'fsr4' { Step-Fsr4 }
    }
}
Write-Host "Done. Start the game with .\run.ps1 play (or play.cmd)"
