# Starts the game natively on Windows: run.sh's counterpart (docs/WINDOWS.md).
#   .\run.ps1 shaders|warm|play [NAME=value...]
# The first run asks where your game folder is and keeps it in run.conf.
# Settings, weakest first: a preset (PROJECT_PRESET), run.conf, then the
# NAME=value arguments. PROJECT_* variables of this window are not used.
# Run it from a normal window, not as administrator.
# If Windows refuses to run scripts: play.cmd, or
#   powershell -ExecutionPolicy Bypass -File .\run.ps1 play
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tools\env.ps1')

# The environment as given, for restarts: nothing set below is carried over.
$given = @{}
foreach ($e in Get-ChildItem Env:) {
    if ($e.Name -notin 'PROJECT_BENCH', 'PROJECT_BENCH_MINUTES') { $given[$e.Name] = $e.Value }
}
$mode = if ($args.Count -gt 0) { [string]$args[0] } else { '' }
$cli = @($args | Select-Object -Skip 1 | ForEach-Object { [string]$_ })
if ($mode -notin 'shaders', 'warm', 'play') {
    Write-Host 'usage: run.ps1 shaders|warm|play [NAME=value...]'
    exit 1
}

# NAME=value arguments, in order.
function Get-Assignments([string[]]$List) {
    $out = [ordered]@{}
    foreach ($kv in $List) {
        if ($kv -match '^([A-Za-z_][A-Za-z0-9_]*)=(.*)$') {
            if ($out.Contains($Matches[1])) { $out.Remove($Matches[1]) }
            $out[$Matches[1]] = $Matches[2]
        }
    }
    return $out
}

$conffile = Join-Path $root 'run.conf'
while ($true) {
    $conf = Read-Conf $conffile
    $given_cli = Get-Assignments $cli
    # Where the game and project.exe are: argument, then run.conf, then this
    # window.
    function Get-Launcher([string]$Name, [string]$Default = '') {
        if ($given_cli.Contains($Name)) { return $given_cli[$Name] }
        if ($conf.Contains($Name)) { return $conf[$Name] }
        $v = [Environment]::GetEnvironmentVariable($Name)
        if ($v) { return $v }
        return $Default
    }
    $game = Get-Launcher 'GAME'
    $interactive = [Environment]::UserInteractive -and -not [Console]::IsInputRedirected
    if (-not ($game -and (Test-Path -LiteralPath $game -PathType Container)) -and -not (Test-Path $conffile) -and $interactive) {
        # First run: ask where the game dump is and keep the answer in run.conf.
        Write-Host 'No run.conf yet. Where is your game folder (the one with MicrosoftGame.config)?'
        while ($true) {
            $answer = (Read-Host 'Game folder').Trim().Trim('"').TrimEnd('\', '/')
            if ($answer -and (Test-Path -LiteralPath (Join-Path $answer 'MicrosoftGame.config'))) {
                $game = (Resolve-Path -LiteralPath $answer).Path
                $quoted = if ($game -notmatch '[\s#]') { $game } elseif ($game -notmatch "'") { "'$game'" } else { "`"$game`"" }
                # Based on run.conf.default: its settings come commented out,
                # so nothing changes until a line is uncommented.
                $lines = @("GAME=$quoted", '')
                $defaults = Join-Path $root 'run.conf.default'
                if (Test-Path $defaults) {
                    $lines += [System.IO.File]::ReadAllLines($defaults) | ForEach-Object { $_ -replace '^([A-Za-z0-9_]+=)', '#$1' }
                }
                [System.IO.File]::WriteAllText($conffile, (($lines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding $false))
                Write-Host "Saved to $conffile"
                $conf = Read-Conf $conffile
                break
            }
            Write-Host "No MicrosoftGame.config in '$answer'. Try again (Ctrl+C to quit)."
        }
    }
    if (-not ($game -and (Test-Path -LiteralPath $game -PathType Container))) {
        Write-Host "no game: write GAME=C:\path\to\your\dump in $conffile"
        exit 1
    }
    $game = (Resolve-Path -LiteralPath $game).Path

    $exe = Get-Launcher 'EXE'
    if (-not $exe) {
        foreach ($c in 'target\release', 'target\diag', 'target\x86_64-pc-windows-msvc\release', 'target\x86_64-pc-windows-msvc\diag') {
            $exe = Join-Path $root "$c\project.exe"
            if (Test-Path $exe) { break }
        }
    }
    if (-not (Test-Path -LiteralPath $exe)) { Write-Host "not built yet: run $root\setup.ps1"; exit 1 }
    $exe = (Resolve-Path -LiteralPath $exe).Path
    # One run at a time: two share the caches.
    $running = @(Get-Process project -ErrorAction SilentlyContinue | Where-Object {
            $_.Path -and ($_.Path -eq $exe -or $_.Path.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase))
        })
    if ($running.Count -gt 0) {
        $id = $running[0].Id
        Write-Host "already running (process $id): it shows no window while it prepares shaders and pipelines."
        Write-Host "Progress: Get-Content -Wait $state\run\last.log    Stop it: Stop-Process -Id $id"
        exit 1
    }

    foreach ($e in @(Get-ChildItem Env: | Where-Object { $_.Name -like 'PROJECT_*' })) { Remove-Item "Env:$($e.Name)" }
    $set = [ordered]@{ PROJECT_BVH_BUILDER = '1'; PROJECT_BVH_IN_PLACE = '1' }
    function Add-Settings($From) {
        foreach ($k in @($From.Keys)) {
            if ($set.Contains($k)) { $set.Remove($k) }
            $set[$k] = $From[$k]
        }
    }
    # A preset is a base below run.conf and the command line.
    $preset = ''
    if ($conf.Contains('PROJECT_PRESET')) { $preset = $conf['PROJECT_PRESET'] }
    if ($given_cli.Contains('PROJECT_PRESET')) { $preset = $given_cli['PROJECT_PRESET'] }
    if ($preset -in 'potato', 'low', 'medium', 'high', 'ultra') {
        $file = Join-Path $root "presets\$preset.conf"
        if (Test-Path $file) { Add-Settings (Read-Conf $file); Write-Host "preset: $preset" }
        else { Write-Warning "preset '$preset' has no presets\$preset.conf" }
    } elseif ($preset) {
        Write-Warning "unknown preset '$preset' (potato, low, medium, high, ultra)"
    }
    foreach ($d in 'cache', 'data', 'run') { New-Item -ItemType Directory -Force (Join-Path $state $d) | Out-Null }
    Add-Settings ([ordered]@{
            PROJECT_GAME_DIR  = $game
            PROJECT_CACHE_DIR = Join-Path $state 'cache'
            PROJECT_DATA_DIR  = Join-Path $state 'data'
        })
    $dxc = Join-Path $root 'deps\dxc'
    if (Test-Path (Join-Path $dxc 'dxil.dll')) {
        Add-Settings ([ordered]@{ PROJECT_DXC = $dxc; PROJECT_DXIL = Join-Path $dxc 'dxil.dll' })
    } else {
        Write-Warning "no deps\dxc\dxil.dll: run $root\setup.ps1 dlls"
    }
    $fsr = Join-Path $root 'deps\fsr4'
    if (Test-Path (Join-Path $fsr 'amd_fidelityfx_upscaler_dx12.dll')) {
        Add-Settings ([ordered]@{ PROJECT_FIDELITYFX_DIR = $fsr })
    }
    # run.conf over the preset, then the menu's files, then the arguments.
    Add-Settings $conf
    Add-Settings ([ordered]@{
            PROJECT_MENU_FILE  = $conffile
            PROJECT_MENU_STATE = $state
            PROJECT_MENU_DEFS  = Join-Path $root 'run.conf.default'
        })
    Add-Settings $given_cli

    # A benchmark run (PROJECT_BENCH=rt|nort): standard benchmark settings
    # over the user's for this run only.
    $bench = ''
    $benchdir = ''
    if ($mode -eq 'play' -and $set['PROJECT_BENCH'] -match '^(rt|nort)$') {
        $bench = $set['PROJECT_BENCH']
        foreach ($k in 'PROJECT_FIDELITYFX_FRAMEGEN', 'PROJECT_FSR_HOST', 'PROJECT_UI_PLANE', 'PROJECT_RENDER_SCALE',
            'PROJECT_PILLARBOX', 'PROJECT_LOD_SCALE', 'PROJECT_SMALL_CULL', 'PROJECT_VEHICLE_LOD_BIAS', 'PROJECT_QUAD_GUARD',
            'PROJECT_BVH_HARDWARE', 'PROJECT_PLACED_COPIED', 'PROJECT_KEEP_GPU_WRITTEN', 'PROJECT_WARM') {
            $set.Remove($k)
        }
        $minutes = if ($set['PROJECT_BENCH_MINUTES']) { $set['PROJECT_BENCH_MINUTES'] } else { '5' }
        $benchdir = Join-Path $state ("benchmark\{0}-{1}" -f (Get-Date -Format 'yyyyMMdd-HHmmss'), $bench)
        New-Item -ItemType Directory -Force $benchdir | Out-Null
        Add-Settings ([ordered]@{
                CONSOLE               = 'series-x'
                PROJECT_FSR_4K        = 'quality'
                PROJECT_OUTPUT        = '3840x2160'
                PROJECT_SKIP_BINK     = '1'
                PROJECT_PANEL         = 'full'
                PROJECT_BVH_BUILDER   = $(if ($bench -eq 'rt') { '1' } else { '0' })
                PROJECT_BENCH_MINUTES = $minutes
                PROJECT_BENCH_DIR     = $benchdir
            })
        $on = if ($bench -eq 'rt') { 'on' } else { 'off' }
        Write-Host "Benchmark (ray tracing $on): the game closes itself after $minutes min of frames. Results: $benchdir"
    }
    if ($set['PROJECT_NATIVE_COMPUTE'] -eq '1' -and -not $set['PROJECT_NATIVE_COMPUTE_ONLY']) {
        $set['PROJECT_NATIVE_COMPUTE_ONLY'] = Join-Path $root 'config\native-compute.txt'
    }
    if ($set['MUTE'] -eq '1') { Write-Warning 'MUTE=1 is for Linux (PulseAudio) only; the game plays sound' }
    foreach ($k in @($set.Keys)) { Set-Setting $k $set[$k] }
    # The launcher's own settings, now that run.conf and the arguments are in.
    function Get-Var([string]$Name, [string]$Default) {
        $v = [Environment]::GetEnvironmentVariable($Name)
        if ($v) { return $v }
        return $Default
    }

    $mem = Get-MemoryState
    $keepFree = [int](Get-Var 'KEEP_FREE' $(if ($mem.TotalMb -le 18432) { '2048' } else { '8192' }))
    $cap = $mem.AvailableMb - $keepFree
    if ($cap -lt 2048) {
        if ($mode -ne 'play') { Write-Host "not enough free memory: $($mem.AvailableMb) MiB available"; exit 1 }
        $cap = 2048
    }
    $log = Join-Path $state ("run\{0}-{1}.log" -f $mode, (Get-Date -Format 'yyyyMMdd-HHmmss'))
    [System.IO.File]::WriteAllText($log, '')
    $last = Join-Path $state 'run\last.log'
    try {
        if (Test-Path $last) { Remove-Item -Force $last }
        New-Item -ItemType HardLink -Path $last -Target $log | Out-Null
    } catch { }
    Write-Host "Binary: $exe"
    # Play in a world runs at 10 GiB and more of its own, besides the
    # title's memory, which here counts against the commit limit too.
    $wantRam = [int](Get-Var 'WANT_RAM' '12288')
    $wantCommit = [int](Get-Var 'WANT_COMMIT' '20480')
    if ($mode -eq 'play' -and $cap -lt $wantRam) {
        Write-Host "warning: the game may use $cap MiB of RAM ($($mem.AvailableMb) MiB available, $keepFree kept free); below $wantRam it pages and stutters."
        Write-Host '         Close what holds memory (largest now below), or set KEEP_FREE lower in run.conf.'
        Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 5 | ForEach-Object {
            Write-Host ('         {0,6} MiB  {1}' -f [int]($_.WorkingSet64 / 1MB), $_.ProcessName)
        }
    }
    if ($mode -eq 'play' -and $mem.CommitLeftMb -lt $wantCommit) {
        Write-Host "warning: Windows can commit $($mem.CommitLeftMb) more MiB (of $($mem.CommitMb), RAM plus page file); the title alone may hold 13.5 GB, and its pages are refused past the limit."
        Write-Host '         Grow the page file, or give the GPU less of the RAM in the firmware setup (WANT_COMMIT sets this check).'
    }

    $argv = switch ($mode) {
        'shaders' {
            # The title's shader archive (shaders.*), else the whole folder.
            $archive = Get-ChildItem -LiteralPath $game -File -Filter 'shaders.*' | Select-Object -First 1
            @('shaders', $(if ($archive) { $archive.FullName } else { $game }))
        }
        'warm' { @('warm', '--used') }
        'play' { @('run', $game, '--execute', '--console', (Get-Var 'CONSOLE' 'series-x')) }
    }
    $flag = Join-Path $state 'restart'
    if (Test-Path $flag) { Remove-Item -Force $flag }
    # While the game runs the PC neither sleeps nor turns its screen off.
    $code = [ProjectLauncher]::Run($exe, [string[]]$argv, $root, $log)

    $next = ''
    $again = $false
    if (Test-Path $flag) {
        # The in-game menu asked for a restart with the settings it saved.
        $next = ([System.IO.File]::ReadAllText($flag)).Trim()
        Remove-Item -Force $flag
        $again = $true
    }
    if ($bench -and -not $again) {
        try { & (Join-Path $root 'tools\bench-results.ps1') $benchdir $bench $code $root }
        catch { Write-Warning "benchmark report not written: $_" }
        # Back to the user's own settings, unless the run was closed by hand.
        if ((Test-Path (Join-Path $benchdir 'bench_stats.txt')) -or $code -ne 0) { $again = $true }
    }
    if (-not $again) { exit $code }

    $cli = @($cli | Where-Object { $_ -notmatch '^PROJECT_BENCH(_MINUTES)?=' })
    if ($next -match '^(rt|nort):([0-9]+)$') {
        $cli += "PROJECT_BENCH=$($Matches[1])", "PROJECT_BENCH_MINUTES=$($Matches[2])"
    }
    Write-Host 'Restarting the game...'
    # Let the old run give its memory back first: until available memory
    # has stopped growing (at most 60 s).
    $prev = 0
    for ($i = 0; $i -lt 60; $i++) {
        $now = (Get-MemoryState).AvailableMb
        if ($prev -gt 0 -and $now - $prev -lt 100) { break }
        $prev = $now
        Start-Sleep -Seconds 1
    }
    Start-Sleep -Seconds 3
    # The environment as given again.
    foreach ($e in @(Get-ChildItem Env:)) {
        if (-not $given.ContainsKey($e.Name)) { [Environment]::SetEnvironmentVariable($e.Name, $null) }
    }
    foreach ($k in $given.Keys) { [Environment]::SetEnvironmentVariable($k, $given[$k]) }
}
