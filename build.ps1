# Builds project.exe natively on Windows (build.sh's counterpart).
#   .\build.ps1                 release build: target\release\project.exe
#   .\build.ps1 diag            diagnostics build: target\diag\project.exe
#   .\build.ps1 [diag] test     other cargo commands, with -- for their own arguments
# PROFILE=diag, PKG (default project) and JOBS work as in build.sh. The
# build runs below normal priority, as build.sh's does under nice.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tools\env.ps1')
$rest = @($args | ForEach-Object { [string]$_ })
$build = if ($env:PROFILE) { $env:PROFILE } else { 'release' }
if ($rest.Count -gt 0 -and $rest[0] -in 'diag', 'release') {
    $build = $rest[0]
    $rest = @($rest | Select-Object -Skip 1)
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Write-Host "no cargo: run $root\setup.ps1 tools"; exit 1 }
$profileArgs = if ($build -eq 'diag') { @('--profile', 'diag', '--features', 'diagnostics') } else { @('--release') }
$cargoArgs = @()
$extra = @()
for ($i = 0; $i -lt $rest.Count; $i++) {
    if ($rest[$i] -eq '--') { $extra = @($rest | Select-Object -Skip ($i + 1)); break }
    $cargoArgs += $rest[$i]
}
if ($cargoArgs.Count -eq 0) { $cargoArgs = @('build') }
# Each rustc of a release build can take 2 GB and more: one job per 2 GB free.
$jobs = $env:JOBS
if (-not $jobs) {
    $free = (Get-MemoryState).AvailableMb
    $jobs = [math]::Max(1, [math]::Min([Environment]::ProcessorCount, [int][math]::Floor($free / 2048)))
}
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-cpu=x86-64-v3'
$pkg = if ($env:PKG) { $env:PKG } else { 'project' }
$self = Get-Process -Id $PID
$priority = $self.PriorityClass
Push-Location $root
try {
    # Children take this priority class from us.
    $self.PriorityClass = 'BelowNormal'
    $all = @($cargoArgs) + @('--locked') + $profileArgs + @('-j', "$jobs", '-p', $pkg)
    if ($extra.Count -gt 0) { $all += @('--') + $extra }
    & cargo @all
    $code = $LASTEXITCODE
} finally {
    $self.PriorityClass = $priority
    Pop-Location
}
exit $code
