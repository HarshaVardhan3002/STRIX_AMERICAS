# Sets the game's own graphics settings (settings.xml in ReVIctory's save folder)
# to the values measured best on a Radeon RX 7000 card: a shorter detail
# distance, fewer small objects and simpler cars far away, less grass far
# away, and no particle or tinted shadows. Fewer draws a frame, so both the
# processor and the card have less to do (docs/my-pc/README.md, run 10).
#
#   powershell -ExecutionPolicy Bypass -File scripts\rx7000-settings.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\rx7000-settings.ps1 -Undo
#
# The first run keeps the file as it was beside it (settings.xml.before-rx7000);
# -Undo puts that back. The game must be closed. The file exists once the game
# has been played to the world one time.
param(
    [switch] $Undo,
    # Where ReVIctory keeps saves; the default unless you set data_dir yourself.
    [string] $DataDir = (Join-Path $env:LOCALAPPDATA 'revictory\data')
)

$ErrorActionPreference = 'Stop'

if (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^victory' }) {
    Write-Host 'Close the game and the ReVIctory launcher first, then run this again.' -ForegroundColor Yellow
    exit 1
}

$files = @(Get-ChildItem -Path (Join-Path $DataDir '*\storage\settings\settings.xml') -ErrorAction SilentlyContinue)
if ($files.Count -eq 0) {
    Write-Host "No settings.xml under $DataDir yet." -ForegroundColor Yellow
    Write-Host 'Play the game once until you are in the world, quit, then run this again.'
    exit 1
}

# The values, and what they do.
$values = [ordered]@{
    lodScale                 = '0.350000'   # detailed models to about 400 m instead of 1,000 m
    smallCullThreshold       = '2.500000'   # small objects drawn only when nearer
    vehicleLodBias           = '0.500000'   # simpler cars in the distance
    grassLod                 = '0.500000'   # grass to half the distance
    shadowParticleShadows    = 'false'      # smoke and particles cast no shadows
    shadowAlphaTintedShadows = 'false'      # no coloured shadows through glass
}

foreach ($f in $files) {
    $file = $f.FullName
    $backup = "$file.before-rx7000"
    if ($Undo) {
        if (Test-Path $backup) {
            Copy-Item $backup $file -Force
            Write-Host "Put back: $file" -ForegroundColor Green
        } else {
            Write-Host "Nothing to put back for $file (no $backup)." -ForegroundColor Yellow
        }
        continue
    }
    if (-not (Test-Path $backup)) {
        Copy-Item $file $backup
        Write-Host "Kept the file as it was: $backup"
    }
    $text = [IO.File]::ReadAllText($file)
    foreach ($name in $values.Keys) {
        $text = [regex]::Replace($text, "(<$name value="")[^""]*(""\s*/>)", "`${1}$($values[$name])`${2}")
    }
    [IO.File]::WriteAllText($file, $text, (New-Object Text.UTF8Encoding $false))
    Write-Host "RX 7000 settings written: $file" -ForegroundColor Green
}
