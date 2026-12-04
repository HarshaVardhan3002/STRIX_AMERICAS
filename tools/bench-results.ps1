# bench_results.txt for a benchmark run: summary report (bench-results.sh on Windows)
# usage: bench-results.ps1 FOLDER rt|nort EXIT_CODE ROOT
param([string]$Dir, [string]$Rt, [int]$Code, [string]$Root)
# git's complaints (not a checkout) must not stop the report.
$ErrorActionPreference = 'Continue'
$s = @{}
$stats = Join-Path $Dir 'bench_stats.txt'
if (Test-Path $stats) {
    foreach ($line in [System.IO.File]::ReadAllLines($stats)) {
        if ($line -match '^([a-z0-9_]+)=(.*)$') { $s[$Matches[1]] = $Matches[2] }
    }
}
function Get-Stat([string]$Key) { if ($s.ContainsKey($Key)) { $s[$Key] } else { 'not measured' } }
$minutes = if ($env:PROJECT_BENCH_MINUTES) { $env:PROJECT_BENCH_MINUTES } else { '5' }
if (Test-Path $stats) {
    $crashes = 'none in this run'
    $played = "$minutes min"
} else {
    $played = 'the run did not finish: fill in how long you played'
    if ($Code -ne 0) { $crashes = "yes, the game crashed or was killed (exit code $Code); see local\run\last.log" }
    else { $crashes = 'none seen (the game was closed before the time was up)' }
}
$fsr = 'FSR (FSR 4), on Quality'
$attention = Join-Path $Root 'local\attention'
if (Test-Path $attention) {
    $off = [System.IO.File]::ReadAllLines($attention) | Where-Object { $_ -like 'PROJECT_FSR_4K=*' } | Select-Object -First 1
    if ($off) { $fsr = "INVALID RUN: FSR 4 was turned off ($($off.Substring('PROJECT_FSR_4K='.Length)))" }
}
$shotFile = Join-Path $Dir 'screenshot.png'
if (Test-Path $shotFile) {
    $w = if ($s.ContainsKey('width')) { $s['width'] } else { '?' }
    $h = if ($s.ContainsKey('height')) { $s['height'] } else { '?' }
    $shot = "$shotFile (${w}x$h)"
} else { $shot = 'none saved: take one in the world at 4K with the panel showing' }
$gpu = (Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }) -join '; '
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
$installed = [math]::Round(((Get-CimInstance Win32_PhysicalMemory | Measure-Object Capacity -Sum).Sum) / 1GB)
$visible = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$ram = if ($installed -gt $visible + 1) { "$installed GB ($visible GB for Windows, the rest the graphics')" } else { "$installed GB" }
$os = Get-CimInstance Win32_OperatingSystem
$version = ''
if (Get-Command git -ErrorAction SilentlyContinue) {
    $version = "$(& git -C $Root log -1 --format='%h (%cs)' 2>$null)"
    if ($LASTEXITCODE -ne 0) { $version = '' }
    if ($version) {
        & git -C $Root diff --quiet HEAD 2>$null
        if ($LASTEXITCODE -ne 0) { $version = "$version, with local changes" }
    }
}
if (-not $version) { $version = 'you: git log -1 in the build folder' }
$on = if ($Rt -eq 'rt') { 'On' } else { 'Off' }
$rtNote = if ($Rt -eq 'rt') { 'RT on' } else { 'RT off' }
$text = @"
== What you tested ==
Build:    project (native Windows)
PC:       you: add it under "My PC" (up to 3), with:
            Graphics card: $gpu
            Processor:     $cpu
            RAM:           $ram
            System:        $($os.Caption) (build $($os.BuildNumber))
Version:  $version

== Your settings ==
Upscaler:     $fsr
Render:       2560x1440 upscaled to a 3840x2160 output
Ray tracing:  $on
Frame generation, RSR, NIS: none
              you: also check nothing in your driver or desktop adds them
              (AFMF, Radeon Super Resolution, Lossless Scaling).

== How far it got ==
you: Doesn't start / Exe runs / First frame / Main menu / In the world / Playable (you controlled a character)
Time played:  $played
Crashes:      $crashes

== Frame rate (at a 4K output) ==
Average:      $(Get-Stat average)
Lowest:       $(Get-Stat lowest)    (slowest whole second)
Highest:      $(Get-Stat highest)    (quickest whole second)
1% low:       $(Get-Stat low_1pct)    (for your notes)
Measured:     $(Get-Stat seconds) s, $(Get-Stat frames) frames (the first minute is left out of runs of 2 min or more;
              loading screens or menus after it are counted: say so, or run again)
Frame-time log: not made by this benchmark. The form takes PresentMon, CapFrameX or OCAT recordings.

== Memory ==
Video memory used:     $(Get-Stat vram_gb) GB (peak, this process)
RAM used by the game:  $(Get-Stat ram_gb) GB (peak working set of the game's process; Task Manager's Details tab to check)
Memory committed:      $(Get-Stat commit_gb) GB by the game at most (its private memory and its physical pages);
                       $(Get-Stat pc_commit_gb) GB by the whole PC at most
Ran out of video memory: you: did you see heavy stutter, missing textures or a warning?
RAM was full:            you: did the PC slow down and page to disk?

== Graphical fidelity ==
you: compare each part of the picture with the Series X.

== Evidence and notes ==
Screenshot:   $shot
Notes:        $rtNote benchmark run ($version): average $(Get-Stat average) fps, 1% low $(Get-Stat low_1pct) fps over $(Get-Stat seconds) s. FSR 4 Quality, 1440p to 4K, no frame generation, intro movies skipped.
"@
$out = Join-Path $Dir 'bench_results.txt'
[System.IO.File]::WriteAllText($out, ($text -replace "`r`n", "`n") + "`n", (New-Object System.Text.UTF8Encoding $false))
Write-Host "Benchmark results: $out"
