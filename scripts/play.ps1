# Starts the title on Windows with the default settings.
#   scripts\play.ps1 -Exe <path of your own copy's executable>
# -RayTracing   the title's own ray-traced indirect light: lit interiors, about a third slower
# -Fsr4K        PC FidelityFX 4.1.2 (quality, balanced or performance), to 3840x2160 or -More @{PROJECT_OUTPUT='2560x1440'}
# -Build        target\diag (the default, the build all measurements are of) or target\release
# -More         other settings: -More @{PROJECT_PANEL='1'}
# Run it from a normal window, not as administrator: the driver then keeps its shader cache elsewhere.
param(
    [Parameter(Mandatory)][string]$Exe,
    [switch]$RayTracing,
    [ValidateSet('quality', 'balanced', 'performance')][string]$Fsr4K,
    [ValidateSet('diag', 'release')][string]$Build = 'diag',
    [hashtable]$More = @{}
)
$settings = @{ PROJECT_D3D12_DRED = 'light' }
if ($RayTracing) { $settings.PROJECT_BVH_BUILDER = '1' }
if ($Fsr4K) { $settings.PROJECT_FSR_4K = $Fsr4K.ToLowerInvariant() }
foreach ($k in $More.Keys) { $settings[$k] = $More[$k] }

$project = Join-Path $PSScriptRoot "..\target\$Build\project.exe"
if (-not (Test-Path $project)) { Write-Host "No $project. Build it first."; exit 1 }
if (-not (Test-Path $Exe)) { Write-Host "No $Exe."; exit 1 }
# (Other settings left over in this window go; where your files are stays.)
$paths = 'PROJECT_CONFIG', 'PROJECT_GAME_DIR', 'PROJECT_CACHE_DIR', 'PROJECT_DATA_DIR', 'PROJECT_FIDELITYFX_DIR'
$inherited = @(Get-ChildItem Env:PROJECT_* | Where-Object { $_.Name -notin $paths })
foreach ($entry in $inherited) { Remove-Item "Env:$($entry.Name)" }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }
$discarded = $inherited | Where-Object {
    $_.Name -notin $More.Keys -and -not $_.Value.Equals([Environment]::GetEnvironmentVariable($_.Name))
} | Sort-Object Name
if ($discarded) {
    Write-Host "Discarded inherited values for $($discarded.Name -join ', '). Use -More to pass them explicitly."
}
$Exe = (Resolve-Path $Exe).Path
Push-Location (Join-Path $PSScriptRoot '..')   # project.toml is looked for here
try { & $project run $Exe --execute } finally { Pop-Location }
