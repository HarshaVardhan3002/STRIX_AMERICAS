# Back up the title's saves and settings (backup-saves.sh on Windows).
# usage: tools\backup-saves.ps1 [-Dest DIR] [-Keep N] [-Data DIR]
#   -Dest DIR   where the archives go (default: <checkout>\saves-backup)
#   -Keep N     keep the newest N archives per data directory (default: 10; 0 keeps all)
#   -Data DIR   one title data directory instead of local\data\*
# The environment variables SAVES_BACKUP_DIR, SAVES_BACKUP_KEEP and
# SAVES_DATA_DIR set the same defaults. The archives are .tar.gz, as on Linux.
param(
    [string]$Dest = $env:SAVES_BACKUP_DIR,
    [string]$Keep = $env:SAVES_BACKUP_KEEP,
    [string]$Data = $env:SAVES_DATA_DIR
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $Dest) { $Dest = Join-Path $root 'saves-backup' }
if (-not $Keep) { $Keep = '10' }
if ($Keep -notmatch '^[0-9]+$') { Write-Host 'saves: -Keep must be a number'; exit 2 }
$keepN = [int]$Keep
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
if ($Data) {
    $sources = @($Data)
    $where = $Data
} else {
    $where = Join-Path $root 'local\data'
    $sources = @(Get-ChildItem -Directory $where -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
}
$found = $false
foreach ($src in $sources) {
    if (-not (Test-Path -LiteralPath $src -PathType Container)) { continue }
    $files = @()
    if (Test-Path -LiteralPath (Join-Path $src 'saves') -PathType Container) { $files += 'saves' }
    if (Test-Path -LiteralPath (Join-Path $src 'storage\settings')) { $files += 'storage/settings' }
    if ($files.Count -eq 0) { continue }
    $found = $true
    $id = (Split-Path -Leaf $src) -replace '[^A-Za-z0-9._-]', '_'
    New-Item -ItemType Directory -Force $Dest | Out-Null
    $out = Join-Path $Dest ("project-saves-$id-{0}.tar.gz" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
    if (Test-Path $out) { $out = $out -replace '\.tar\.gz$', "-$PID.tar.gz" }
    & $tar czf "$out.part" -C $src @files
    if ($LASTEXITCODE -ne 0) {
        Remove-Item -Force -ErrorAction SilentlyContinue "$out.part"
        Write-Host "saves: backup of $src failed; not updating"
        exit 1
    }
    Move-Item -Force "$out.part" $out
    Write-Host "saves: $out"
    Write-Host "saves: restore with: tar xzf `"$out`" -C `"$src`""
    if ($keepN -gt 0) {
        Get-ChildItem -File $Dest -Filter "project-saves-$id-*.tar.gz" | Sort-Object LastWriteTime -Descending |
            Select-Object -Skip $keepN | Remove-Item -Force
    }
}
if (-not $found) { Write-Host "saves: none found under $where, nothing to back up" }
