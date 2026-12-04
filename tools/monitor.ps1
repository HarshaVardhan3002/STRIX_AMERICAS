# Live monitor of a run: a window that follows the runtime's log while the
# game runs, and writes what it saw to a report.
#   .\tools\monitor.ps1                 # follows the newest log of local\run
#   .\tools\monitor.ps1 -Log <file>     # follows that file
#   .\tools\monitor.ps1 -Log <file> -Once   # reads it once, writes the report, no window
# or double-click monitor.cmd.
#
# The log: run.ps1 writes local\run\<mode>-<time>.log. Started any other way,
# set PROJECT_LOG_FILE=<file> for project.exe and the runtime writes its log
# there too; the monitor follows PROJECT_LOG_FILE when it is set in its own
# window. It never starts, stops or touches the game; it only reads the log,
# the crash log the runtime names in it, and project.exe's counters (CPU,
# memory, GPU) from Windows.
#
# What it watches:
#   frames      the runtime's "frame" line (fps, frame time and where it went)
#   drops       "long frame" lines: a frame over 50 ms, with its breakdown
#   slow        an fps line under 80% of the title's frame rate
#   stalls      no frame line for 10 s while project.exe runs
#   warnings and errors of the log, grouped by message
#   crashes     panics, unhandled exceptions, a removed GPU, the crash log,
#               and how project.exe ended (its exit code)
#   your marks  the "Mark this moment" button (or F8): a note in the report
#               at that time, with the log lines just before it
#
# The report (local\monitor\<time>.md, and last.md, with <time>-samples.csv)
# is written every 5 s and when the window closes.
param(
    [string]$Log = '',
    [switch]$Once,
    # The runtime's process name (project.exe).
    [string]$Process = 'project',
    # For checking the window: close after this many seconds, saving a
    # picture of it first if -Snapshot names a .png.
    [int]$CloseAfter = 0,
    [string]$Snapshot = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$state = Join-Path $root 'local'
$runDir = Join-Path $state 'run'
$monDir = Join-Path $state 'monitor'
New-Item -ItemType Directory -Force -Path $monDir | Out-Null

$script:Fixed = $Log
if (-not $script:Fixed -and $env:PROJECT_LOG_FILE) { $script:Fixed = $env:PROJECT_LOG_FILE }

$ansi = [regex]'\x1b\[[0-9;?]*[A-Za-z]'
$head = [regex]'^(?<ts>\d{4}-\d\d-\d\dT[0-9:.]+(?:Z|[+-]\d\d:?\d\d)?)\s+(?<lvl>TRACE|DEBUG|INFO|WARN|ERROR)\s+(?<rest>.*)$'
$fieldRx = [regex]'(?<k>[A-Za-z_][A-Za-z0-9_]*)=(?:"(?<q>[^"]*)"|(?<v>\S+))'
$numbers = [regex]'0x[0-9A-Fa-f]+|\d+(\.\d+)?'
$culture = [System.Globalization.CultureInfo]::InvariantCulture

function New-Model([string]$Path) {
    return @{
        Path = $Path; Pos = [long]0; Partial = ''; Lines = 0
        Started = Get-Date; FirstTs = $null; LastTs = $null
        Ring = New-Object 'System.Collections.Generic.Queue[string]'
        Fps = New-Object 'System.Collections.Generic.List[object]'
        Long = New-Object 'System.Collections.Generic.List[object]'
        Samples = New-Object 'System.Collections.Generic.List[object]'
        Events = [ordered]@{}
        Latest = [ordered]@{}
        IntervalMs = 0.0
        LastFrameAt = $null; Stalled = $false
        Crash = ''; CrashPos = [long]0; CrashSeen = $false; LastFrameLine = ''
        Proc = $null; ProcName = ''; CpuLast = $null; CpuAt = $null; Exited = $false
        Gpu = @(); GpuMem = @(); GpuListed = [datetime]::MinValue
        Now = @{ Fps = $null; Ms = $null; Cpu = $null; Gpu = $null; Ws = $null; GpuMb = $null }
        Changed = $true
    }
}
$script:M = New-Model $script:Fixed

function Get-Fields([string]$Text) {
    $f = @{}
    foreach ($fm in $fieldRx.Matches($Text)) {
        $f[$fm.Groups['k'].Value] = if ($fm.Groups['q'].Success) { $fm.Groups['q'].Value } else { $fm.Groups['v'].Value }
    }
    return $f
}

function Get-Num($Value) {
    if ($null -eq $Value) { return $null }
    $d = 0.0
    if ([double]::TryParse(([string]$Value).TrimEnd('m', 's', 'u', [char]0xB5, 'n'), [System.Globalization.NumberStyles]::Float, $culture, [ref]$d)) { return $d }
    return $null
}

# A Duration as Rust prints it (33.333ms, 1.5s, 16667us with the micro sign) in milliseconds.
function Get-Ms([string]$Text) {
    if ($Text -match ('^([0-9.]+)(ns|' + [char]0xB5 + 's|us|ms|s)$')) {
        $n = [double]::Parse($Matches[1], $culture)
        switch ($Matches[2]) { 'ns' { return $n / 1e6 } 'ms' { return $n } 's' { return $n * 1e3 } default { return $n / 1e3 } }
    }
    return $null
}

function Get-Time([string]$Ts) {
    try {
        return [datetime]::Parse($Ts, $culture, [System.Globalization.DateTimeStyles]::RoundtripKind).ToLocalTime()
    } catch { return Get-Date }
}

# An event of `kind`, grouped by its message with the numbers taken out; the
# first of each keeps the log lines before it.
function Add-Event([string]$Kind, [string]$Text, [datetime]$At, [switch]$Single, [string]$Key = '') {
    $M = $script:M
    $key = if ($Key) { "$Kind|$Key" } elseif ($Single) { "$Kind|$($At.Ticks)|$Text" } else { $Kind + '|' + $numbers.Replace($Text, '#') }
    if ($key.Length -gt 300) { $key = $key.Substring(0, 300) }
    $e = $M.Events[$key]
    if ($null -eq $e) {
        $context = @($M.Ring.ToArray())
        if ($M.LastFrameLine) { $context = @('(the last frame line) ' + $M.LastFrameLine) + $context }
        $e = @{ Kind = $Kind; Text = $Text; First = $At; Last = $At; Count = 0; Context = ($context -join "`n") }
        $M.Events[$key] = $e
    }
    $e.Count++
    $e.Last = $At
    $e.Text = $Text
    $M.Changed = $true
}

function Read-Line([string]$Raw) {
    $M = $script:M
    $line = $ansi.Replace($Raw, '').TrimEnd("`r")
    if ($line.Length -eq 0) { return }
    $M.Lines++
    # The lines kept before an event: all but the frame lines (those are in
    # the frames table; the last one is kept apart).
    if ($line -match '\bstats: frame\b') { $M.LastFrameLine = $line }
    else {
        $M.Ring.Enqueue($line)
        while ($M.Ring.Count -gt 30) { [void]$M.Ring.Dequeue() }
    }
    $hm = $head.Match($line)
    if (-not $hm.Success) {
        # Lines of their own: a panic, the crash handler's report (at the
        # log's last time).
        $at = if ($M.LastTs) { $M.LastTs } else { Get-Date }
        if ($line -match 'panicked at|^Project: panic') { Add-Event 'PANIC' $line $at }
        elseif ($line -match 'unhandled exception|EXCEPTION_ACCESS_VIOLATION|access violation') { Add-Event 'CRASH' $line $at }
        return
    }
    $at = Get-Time $hm.Groups['ts'].Value
    if ($null -eq $M.FirstTs) { $M.FirstTs = $at }
    $M.LastTs = $at
    $lvl = $hm.Groups['lvl'].Value
    $rest = $hm.Groups['rest'].Value

    if ($rest -match '\bstats: frame\b(.*)$') {
        $f = Get-Fields $Matches[1]
        $row = [pscustomobject]@{
            T = $at; Fps = (Get-Num $f['fps']); Ms = (Get-Num $f['frame_ms'])
            Prep = (Get-Num $f['preparing_ms']); GpuWait = (Get-Num $f['gpu_wait_ms'])
            Copy = (Get-Num $f['copy_ms']); Tex = (Get-Num $f['texture_ms'])
            Draws = (Get-Num $f['draws']); Dropped = (Get-Num $f['dropped'])
        }
        $M.Fps.Add($row)
        $M.Now.Fps = $row.Fps; $M.Now.Ms = $row.Ms
        $M.LastFrameAt = Get-Date
        if ($M.Stalled) { $M.Stalled = $false; Add-Event 'RESUMED' 'frame lines again after a stall' $at -Single }
        if ($M.IntervalMs -gt 0 -and $null -ne $row.Fps) {
            $target = 1000.0 / $M.IntervalMs
            if ($row.Fps -lt 0.8 * $target) {
                Add-Event 'SLOW' ("under {0:N0} fps (the title's rate is {1:N1})" -f (0.8 * $target), $target) $at
            }
        }
        $M.Changed = $true
        return
    }
    if ($rest -match ': long frame\b(.*)$') {
        $f = Get-Fields $Matches[1]
        $ms = Get-Num $f['ms']
        $parts = @('preparing_ms', 'gpu_wait_ms', 'copy_ms', 'texture_ms') | Where-Object { $f.ContainsKey($_) } |
            ForEach-Object { '{0} {1}' -f ($_ -replace '_ms$', ''), $f[$_] }
        $M.Long.Add([pscustomobject]@{ T = $at; Ms = $ms; Parts = ($parts -join ', '); Context = ($M.Ring.ToArray() | Select-Object -Last 12) -join "`n" })
        $band = if ($ms -ge 250) { 'over 250 ms' } elseif ($ms -ge 100) { '100 to 250 ms' } else { '50 to 100 ms' }
        Add-Event 'DROP' ("frames of $band (latest {0} ms)" -f (Format-N $ms)) $at -Key $band
        return
    }
    if ($rest -match ': frame interval\b(.*)$') {
        $f = Get-Fields $Matches[1]
        $ms = Get-Ms $f['interval']
        if ($null -ne $ms -and $ms -gt 0) { $M.IntervalMs = $ms }
        $M.Latest['frame interval'] = $Matches[1].Trim()
    } elseif ($rest -match ': crash log\b(.*)$') {
        $p = (Get-Fields $Matches[1])['path']
        if ($p) { $M.Crash = $p; $M.Latest['crash log'] = $p }
    } elseif ($rest -match ': (title memory|frame pacing[^:]*|frame clock|host capabilities|working set[^ ]*)\b(.*)$') {
        $M.Latest[$Matches[1]] = $Matches[2].Trim()
    }
    if ($rest -match 'DEVICE_REMOVED|device removed|removed the device|DXGI_ERROR_DEVICE|DRIVER_INTERNAL_ERROR') {
        Add-Event 'GPU LOST' $rest $at
    } elseif ($rest -match 'panicked at') {
        Add-Event 'PANIC' $rest $at
    } elseif ($lvl -eq 'ERROR') {
        Add-Event 'ERROR' $rest $at
    } elseif ($lvl -eq 'WARN') {
        Add-Event 'WARN' $rest $at
    }
}

# New bytes of a growing file from `pos`: the text and the new position.
function Read-New([string]$Path, [long]$Pos) {
    $fs = [System.IO.File]::Open($Path, 'Open', 'Read', [System.IO.FileShare]'ReadWrite, Delete')
    try {
        if ($fs.Length -lt $Pos) { $Pos = 0 }
        if ($fs.Length -eq $Pos) { return @('', $Pos) }
        [void]$fs.Seek($Pos, 'Begin')
        $want = [int][Math]::Min($fs.Length - $Pos, 8MB)
        $buf = New-Object byte[] $want
        $n = $fs.Read($buf, 0, $want)
        return @([System.Text.Encoding]::UTF8.GetString($buf, 0, $n), ($Pos + $n))
    } finally { $fs.Dispose() }
}

function Read-Log {
    $M = $script:M
    if (-not $M.Path -or -not (Test-Path -LiteralPath $M.Path)) { return }
    $r = Read-New $M.Path $M.Pos
    $M.Pos = $r[1]
    if ($r[0].Length -gt 0) {
        $text = $M.Partial + $r[0]
        $parts = $text.Split("`n")
        $M.Partial = $parts[-1]
        for ($i = 0; $i -lt $parts.Length - 1; $i++) { Read-Line $parts[$i] }
    }
    if ($M.Crash -and (Test-Path -LiteralPath $M.Crash)) {
        if ($M.CrashPos -eq 0 -and -not $M.CrashSeen) {
            # Only what this run adds: the file keeps earlier runs' crashes.
            $M.CrashPos = (Get-Item -LiteralPath $M.Crash).Length
            $M.CrashSeen = $true
        }
        $c = Read-New $M.Crash $M.CrashPos
        $M.CrashPos = $c[1]
        if ($c[0].Trim().Length -gt 0) {
            $first = ($c[0].Trim() -split "`n")[0]
            Add-Event 'CRASH' ("crash log: " + $first.Trim()) (Get-Date) -Single
            $key = @($M.Events.Keys)[-1]
            $M.Events[$key].Context = $c[0].Trim()
        }
    }
}

# The newest run log, when none was named.
function Find-Log {
    if ($script:Fixed) { return $script:Fixed }
    if (-not (Test-Path $runDir)) { return '' }
    $f = Get-ChildItem -LiteralPath $runDir -Filter '*.log' -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -ne 'last.log' } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($f) { return $f.FullName }
    return ''
}

# project.exe's processor, memory and GPU, once a second.
function Read-Process {
    $M = $script:M
    $now = Get-Date
    if ($null -eq $M.Proc -or $M.Exited) {
        # The newest; a process run as administrator does not tell its
        # start or processor time to this window (then: the highest id).
        $p = Get-Process -Name $Process -ErrorAction SilentlyContinue |
            Sort-Object @{ e = { try { $_.StartTime } catch { [datetime]::MinValue } } }, Id -Descending | Select-Object -First 1
        if ($p -and ($null -eq $M.Proc -or $p.Id -ne $M.Proc.Id)) {
            try { $null = $p.Handle } catch { }
            $M.Proc = $p; $M.Exited = $false; $M.CpuLast = $null
            $M.GpuListed = [datetime]::MinValue
            Add-Event 'START' ("$Process.exe started (process {0})" -f $p.Id) $now -Single
        }
    }
    $p = $M.Proc
    if ($null -eq $p -or $M.Exited) { $M.Now.Cpu = $null; $M.Now.Gpu = $null; return }
    $p.Refresh()
    if ($p.HasExited) {
        $M.Exited = $true
        $code = $null
        try { $code = $p.ExitCode } catch { }
        if ($null -eq $code) { Add-Event 'EXIT' "$Process.exe ended (exit code unknown)" $now -Single }
        elseif ($code -eq 0) { Add-Event 'EXIT' "$Process.exe ended normally (exit code 0)" $now -Single }
        else { Add-Event 'CRASH' ("$Process.exe ended with exit code 0x{0:X8} ({1})" -f $code, $code) $now -Single }
        return
    }
    $cpu = $null
    try { $cpu = $p.TotalProcessorTime } catch { $M.Now.Cpu = $null }
    if ($null -ne $cpu -and $null -ne $M.CpuLast) {
        $wall = ($now - $M.CpuAt).TotalSeconds
        if ($wall -gt 0) { $M.Now.Cpu = 100.0 * ($cpu - $M.CpuLast).TotalSeconds / $wall / [Environment]::ProcessorCount }
    }
    $M.CpuLast = $cpu; $M.CpuAt = $now
    $M.Now.Ws = $p.WorkingSet64 / 1MB
    # The GPU's counters for this process (Windows' own, as Task Manager shows).
    if (($now - $M.GpuListed).TotalSeconds -gt 10) {
        $M.GpuListed = $now
        $tag = "pid_$($p.Id)_"
        try {
            $M.Gpu = @((New-Object System.Diagnostics.PerformanceCounterCategory 'GPU Engine').GetInstanceNames() |
                Where-Object { $_.Contains($tag) -and $_.EndsWith('engtype_3D') } |
                ForEach-Object { New-Object System.Diagnostics.PerformanceCounter 'GPU Engine', 'Utilization Percentage', $_, $true })
            $M.GpuMem = @((New-Object System.Diagnostics.PerformanceCounterCategory 'GPU Process Memory').GetInstanceNames() |
                Where-Object { $_.Contains($tag) } |
                ForEach-Object { New-Object System.Diagnostics.PerformanceCounter 'GPU Process Memory', 'Dedicated Usage', $_, $true
                                 New-Object System.Diagnostics.PerformanceCounter 'GPU Process Memory', 'Shared Usage', $_, $true })
        } catch { $M.Gpu = @(); $M.GpuMem = @() }
    }
    try {
        $sum = 0.0; foreach ($c in $M.Gpu) { $sum += $c.NextValue() }
        $M.Now.Gpu = [Math]::Min(100.0, $sum)
        $mem = 0.0; foreach ($c in $M.GpuMem) { $mem += $c.NextValue() }
        $M.Now.GpuMb = $mem / 1MB
    } catch { $M.Now.Gpu = $null }
    $M.Samples.Add([pscustomobject]@{ T = $now; Fps = $M.Now.Fps; Ms = $M.Now.Ms; Cpu = $M.Now.Cpu; Gpu = $M.Now.Gpu; WsMb = $M.Now.Ws; GpuMb = $M.Now.GpuMb })
    # A stall: the game runs but has shown no frame line for 10 s.
    if ($M.LastFrameAt -and -not $M.Stalled -and ($now - $M.LastFrameAt).TotalSeconds -gt 10) {
        $M.Stalled = $true
        Add-Event 'STALL' ("no frame line for 10 s while $Process.exe runs (CPU {0:N0}%, GPU {1:N0}%)" -f $M.Now.Cpu, $M.Now.Gpu) $now
    }
    $M.Changed = $true
}

function Add-Mark([string]$Note) {
    if (-not $Note) { $Note = 'marked' }
    Add-Event 'MARK' $Note (Get-Date) -Single
}

function Get-Stat($Values, [double]$Q) {
    $v = @($Values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($v.Count -eq 0) { return $null }
    return $v[[int][Math]::Floor($Q * ($v.Count - 1))]
}

function Format-N($Value, [string]$Fmt = 'N1') {
    if ($null -eq $Value) { return '-' }
    return ([double]$Value).ToString($Fmt, $culture)
}

function Write-Report {
    $M = $script:M
    if (-not $M.Path) { return }
    $stamp = $M.Started.ToString('yyyyMMdd-HHmmss')
    $file = Join-Path $monDir "$stamp.md"
    $out = New-Object System.Text.StringBuilder
    function L([string]$s = '') { [void]$out.AppendLine($s) }
    L '# Run monitor report'
    L ''
    L "Log: ``$($M.Path)`` ($($M.Lines) lines)"
    if ($M.FirstTs) { L ("Log time: {0:yyyy-MM-dd HH:mm:ss} to {1:HH:mm:ss}" -f $M.FirstTs, $M.LastTs) }
    L ("Report written: {0:yyyy-MM-dd HH:mm:ss}" -f (Get-Date))
    if ($M.Proc) { L ("$Process.exe: process {0}, {1}" -f $M.Proc.Id, $(if ($M.Exited) { 'ended' } else { 'running' })) }
    if ($M.IntervalMs -gt 0) { L ("The title's frame interval: {0:N3} ms ({1:N1} fps)" -f $M.IntervalMs, (1000 / $M.IntervalMs)) }
    L ''
    L '## Frames'
    L ''
    $fps = @($M.Fps | ForEach-Object { $_.Fps })
    if ($fps.Count -gt 0) {
        $avg = ($fps | Where-Object { $null -ne $_ } | Measure-Object -Average).Average
        L ("{0} frame lines. fps: average {1}, lowest {2}, 5th percentile {3}, median {4}" -f $fps.Count, (Format-N $avg), (Format-N (Get-Stat $fps 0)), (Format-N (Get-Stat $fps 0.05)), (Format-N (Get-Stat $fps 0.5)))
        $ms = @($M.Fps | ForEach-Object { $_.Ms })
        L ("frame time ms: median {0}, 95th percentile {1}, highest {2}" -f (Format-N (Get-Stat $ms 0.5)), (Format-N (Get-Stat $ms 0.95)), (Format-N (Get-Stat $ms 1)))
        foreach ($k in 'Prep', 'GpuWait', 'Copy', 'Tex') {
            $v = @($M.Fps | ForEach-Object { $_.$k })
            L ("  {0} ms per frame: median {1}, 95th percentile {2}" -f $k, (Format-N (Get-Stat $v 0.5) 'N2'), (Format-N (Get-Stat $v 0.95) 'N2'))
        }
    } else { L 'No frame lines yet.' }
    $long = $M.Long.ToArray()
    L ''
    L ("Frames over 50 ms: {0}; over 100 ms: {1}; over 250 ms: {2}" -f $long.Count, @($long | Where-Object { $_.Ms -ge 100 }).Count, @($long | Where-Object { $_.Ms -ge 250 }).Count)
    if ($long.Count -gt 0) {
        L ''
        L '| time | ms | where it went |'
        L '|---|---|---|'
        foreach ($x in ($long | Sort-Object Ms -Descending | Select-Object -First 25)) {
            L ("| {0:HH:mm:ss.fff} | {1} | {2} |" -f $x.T, (Format-N $x.Ms), $x.Parts)
        }
    }
    L ''
    L '## Events'
    L ''
    if ($M.Events.Count -eq 0) { L 'None.' } else {
        L '| first | last | kind | count | message |'
        L '|---|---|---|---|---|'
        $order = @{ 'CRASH' = 0; 'PANIC' = 0; 'GPU LOST' = 0; 'STALL' = 1; 'MARK' = 1; 'ERROR' = 2; 'DROP' = 3; 'SLOW' = 3; 'WARN' = 4 }
        foreach ($e in ($M.Events.Values | Sort-Object @{ e = { if ($order.ContainsKey($_.Kind)) { $order[$_.Kind] } else { 5 } } }, @{ e = { $_.First } })) {
            $t = $e.Text -replace '\|', '/'
            if ($t.Length -gt 220) { $t = $t.Substring(0, 220) + '...' }
            L ("| {0:HH:mm:ss} | {1:HH:mm:ss} | {2} | {3} | {4} |" -f $e.First, $e.Last, $e.Kind, $e.Count, $t)
        }
        L ''
        L '## Log lines before each crash, error, stall and mark'
        foreach ($e in ($M.Events.Values | Where-Object { $_.Kind -in 'CRASH', 'PANIC', 'GPU LOST', 'STALL', 'MARK', 'ERROR' })) {
            L ''
            L ("### {0} at {1:HH:mm:ss}: {2}" -f $e.Kind, $e.First, $(if ($e.Text.Length -gt 120) { $e.Text.Substring(0, 120) + '...' } else { $e.Text }))
            L ''
            L '```'
            L $e.Context
            L '```'
        }
    }
    if ($M.Latest.Count -gt 0) {
        L ''
        L '## Latest status lines'
        L ''
        foreach ($k in $M.Latest.Keys) { L ("- {0}: {1}" -f $k, $M.Latest[$k]) }
    }
    [System.IO.File]::WriteAllText($file, $out.ToString())
    [System.IO.File]::WriteAllText((Join-Path $monDir 'last.md'), $out.ToString())
    $csv = Join-Path $monDir "$stamp-frames.csv"
    $M.Fps | Select-Object @{ n = 'time'; e = { $_.T.ToString('HH:mm:ss.fff') } }, Fps, Ms, Prep, GpuWait, Copy, Tex, Draws, Dropped |
        Export-Csv -NoTypeInformation -Path $csv
    if ($M.Samples.Count -gt 0) {
        $M.Samples | Select-Object @{ n = 'time'; e = { $_.T.ToString('HH:mm:ss') } }, Fps, Ms, Cpu, Gpu, WsMb, GpuMb |
            Export-Csv -NoTypeInformation -Path (Join-Path $monDir "$stamp-samples.csv")
    }
    return $file
}

if ($Once) {
    if (-not $script:M.Path) { $script:M.Path = Find-Log }
    if (-not $script:M.Path) { Write-Host 'no log found: give -Log <file>'; exit 1 }
    do { $before = $script:M.Pos; Read-Log } while ($script:M.Pos -ne $before)
    if ($script:M.Partial) { Read-Line $script:M.Partial; $script:M.Partial = '' }
    $file = Write-Report
    Write-Host "report: $file"
    exit 0
}

# ---------------------------------------------------------------- the window
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$bg = [System.Drawing.Color]::FromArgb(24, 26, 30)
$panelBg = [System.Drawing.Color]::FromArgb(34, 37, 43)
$fg = [System.Drawing.Color]::FromArgb(222, 226, 232)
$dim = [System.Drawing.Color]::FromArgb(140, 148, 160)
$font = New-Object System.Drawing.Font 'Segoe UI', 9.5
$big = New-Object System.Drawing.Font 'Segoe UI Semibold', 15

$form = New-Object System.Windows.Forms.Form
$form.Text = 'Strix run monitor'
$form.Size = New-Object System.Drawing.Size 1180, 780
$form.BackColor = $bg; $form.ForeColor = $fg; $form.Font = $font
$form.KeyPreview = $true

$tiles = New-Object System.Windows.Forms.TableLayoutPanel
$tiles.Dock = 'Top'; $tiles.Height = 70; $tiles.ColumnCount = 7; $tiles.RowCount = 1; $tiles.BackColor = $bg
for ($i = 0; $i -lt 7; $i++) { [void]$tiles.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle 'Percent', 14.28)) }
$tile = @{}
foreach ($name in 'fps', 'frame ms', 'drops', 'CPU', 'GPU', 'memory', 'status') {
    $p = New-Object System.Windows.Forms.Panel
    $p.Dock = 'Fill'; $p.BackColor = $panelBg; $p.Margin = New-Object System.Windows.Forms.Padding 4
    $cap = New-Object System.Windows.Forms.Label
    $cap.Text = $name; $cap.ForeColor = $dim; $cap.Dock = 'Top'; $cap.Height = 20; $cap.Padding = New-Object System.Windows.Forms.Padding 6, 3, 0, 0
    $val = New-Object System.Windows.Forms.Label
    $val.Text = '-'; $val.Font = $big; $val.Dock = 'Fill'; $val.Padding = New-Object System.Windows.Forms.Padding 6, 0, 0, 0
    $p.Controls.Add($val); $p.Controls.Add($cap)
    $tiles.Controls.Add($p)
    $tile[$name] = $val
}

$bar = New-Object System.Windows.Forms.FlowLayoutPanel
$bar.Dock = 'Top'; $bar.Height = 36; $bar.WrapContents = $false; $bar.BackColor = $bg; $bar.Padding = New-Object System.Windows.Forms.Padding 4, 4, 4, 0
function New-Button([string]$Text) {
    $b = New-Object System.Windows.Forms.Button
    $b.Text = $Text; $b.AutoSize = $true; $b.FlatStyle = 'Flat'; $b.BackColor = $panelBg; $b.ForeColor = $fg
    $bar.Controls.Add($b); return $b
}
$markBtn = New-Button 'Mark this moment (F8)'
$noteBox = New-Object System.Windows.Forms.TextBox
$noteBox.Width = 330; $noteBox.BackColor = $panelBg; $noteBox.ForeColor = $fg; $noteBox.BorderStyle = 'FixedSingle'
$noteBox.Margin = New-Object System.Windows.Forms.Padding 3, 6, 3, 3
$bar.Controls.Add($noteBox)
$reportBtn = New-Button 'Write report now'
$folderBtn = New-Button 'Open report folder'
$source = New-Object System.Windows.Forms.Label
$source.AutoSize = $true; $source.ForeColor = $dim; $source.Margin = New-Object System.Windows.Forms.Padding 10, 9, 3, 3
$bar.Controls.Add($source)

$split = New-Object System.Windows.Forms.SplitContainer
$split.Dock = 'Fill'; $split.Orientation = 'Horizontal'; $split.BackColor = $bg
$split.SplitterDistance = 330

$graph = New-Object System.Windows.Forms.PictureBox
$graph.Dock = 'Fill'; $graph.BackColor = $panelBg
$split.Panel1.Controls.Add($graph)

$lower = New-Object System.Windows.Forms.SplitContainer
$lower.Dock = 'Fill'; $lower.BackColor = $bg
$split.Panel2.Controls.Add($lower)

$list = New-Object System.Windows.Forms.ListView
$list.Dock = 'Fill'; $list.View = 'Details'; $list.FullRowSelect = $true
$list.BackColor = $panelBg; $list.ForeColor = $fg; $list.BorderStyle = 'None'; $list.HideSelection = $false
foreach ($c in @(@('last', 70), @('kind', 75), @('count', 55), @('what', 520))) { [void]$list.Columns.Add($c[0], $c[1]) }
$lower.Panel1.Controls.Add($list)

$detail = New-Object System.Windows.Forms.TextBox
$detail.Dock = 'Fill'; $detail.Multiline = $true; $detail.ReadOnly = $true; $detail.ScrollBars = 'Both'; $detail.WordWrap = $false
$detail.BackColor = [System.Drawing.Color]::FromArgb(18, 20, 24); $detail.ForeColor = $fg
$detail.Font = New-Object System.Drawing.Font 'Consolas', 9
$detail.Text = 'Pick an event to see the log lines before it.'
$lower.Panel2.Controls.Add($detail)

$form.Controls.Add($split)
$form.Controls.Add($bar)
$form.Controls.Add($tiles)
$form.Add_Shown({ $lower.SplitterDistance = [int]($lower.Width * 0.58) })

$kindColor = @{
    'CRASH' = [System.Drawing.Color]::FromArgb(255, 95, 95); 'PANIC' = [System.Drawing.Color]::FromArgb(255, 95, 95)
    'GPU LOST' = [System.Drawing.Color]::FromArgb(255, 95, 95); 'ERROR' = [System.Drawing.Color]::FromArgb(255, 140, 110)
    'STALL' = [System.Drawing.Color]::FromArgb(255, 170, 80); 'DROP' = [System.Drawing.Color]::FromArgb(250, 200, 90)
    'SLOW' = [System.Drawing.Color]::FromArgb(250, 200, 90); 'WARN' = [System.Drawing.Color]::FromArgb(230, 215, 140)
    'MARK' = [System.Drawing.Color]::FromArgb(120, 190, 255); 'START' = $dim; 'EXIT' = $dim; 'RESUMED' = $dim
}

$list.Add_SelectedIndexChanged({
    if ($list.SelectedItems.Count -eq 0) { return }
    $e = $script:M.Events[[string]$list.SelectedItems[0].Tag]
    if ($null -eq $e) { return }
    $text = "{0}  {1}  first {2:HH:mm:ss}  last {3:HH:mm:ss}  x{4}`r`n{5}`r`n`r`nThe log lines before the first one:`r`n{6}" -f $e.Kind, '', $e.First, $e.Last, $e.Count, $e.Text, $e.Context
    if ($e.Kind -eq 'DROP') {
        $worst = $script:M.Long | Sort-Object Ms -Descending | Select-Object -First 1
        if ($worst) { $text += "`r`n`r`nThe worst frame so far: {0} ms at {1:HH:mm:ss.fff} ({2})`r`n{3}" -f (Format-N $worst.Ms), $worst.T, $worst.Parts, $worst.Context }
    }
    $detail.Text = $text -replace "(?<!`r)`n", "`r`n"
})

$doMark = {
    Add-Mark $noteBox.Text
    $noteBox.Text = ''
    Update-List
}
$markBtn.Add_Click($doMark)
$form.Add_KeyDown({ param($s, $e) if ($e.KeyCode -eq 'F8') { & $doMark; $e.Handled = $true } })
$noteBox.Add_KeyDown({ param($s, $e) if ($e.KeyCode -eq 'Enter') { & $doMark; $e.SuppressKeyPress = $true } })
$reportBtn.Add_Click({ $f = Write-Report; if ($f) { $source.Text = "report: $f" } })
$folderBtn.Add_Click({ Start-Process explorer.exe $monDir })

function Update-List {
    $M = $script:M
    $list.BeginUpdate()
    $list.Items.Clear()
    foreach ($k in @($M.Events.Keys | Sort-Object { $M.Events[$_].Last } -Descending | Select-Object -First 400)) {
        $e = $M.Events[$k]
        $text = $e.Text
        if ($text.Length -gt 300) { $text = $text.Substring(0, 300) }
        $item = New-Object System.Windows.Forms.ListViewItem ($e.Last.ToString('HH:mm:ss'))
        [void]$item.SubItems.Add($e.Kind)
        [void]$item.SubItems.Add([string]$e.Count)
        [void]$item.SubItems.Add($text)
        $item.Tag = $k
        if ($kindColor.ContainsKey($e.Kind)) { $item.ForeColor = $kindColor[$e.Kind] }
        [void]$list.Items.Add($item)
    }
    $list.EndUpdate()
}

# The last five minutes: fps (green, left scale), the title's rate (grey),
# frames over 50 ms (red bars, right scale up to 250 ms), CPU and GPU of
# project.exe (blue and orange, in the strip below), marks (blue lines).
function Draw-Graph {
    $M = $script:M
    $w = [Math]::Max(200, $graph.Width); $h = [Math]::Max(120, $graph.Height)
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear($panelBg)
    $left = 44; $right = $w - 50; $top = 22; $strip = 70; $bottom = $h - $strip - 24
    $now = Get-Date
    # The run so far, from one minute up to the last five.
    $span = 300.0
    if ($M.Fps.Count -gt 0) { $span = [Math]::Min(300.0, [Math]::Max(60.0, ($now - $M.Fps[0].T).TotalSeconds * 1.05)) }
    $step = if ($span -le 90) { 15 } elseif ($span -le 180) { 30 } else { 60 }
    $x = { param($t) $left + ($right - $left) * (1 - ($now - $t).TotalSeconds / $span) }
    $target = if ($M.IntervalMs -gt 0) { 1000.0 / $M.IntervalMs } else { 0 }
    $recent = @($M.Fps | Where-Object { ($now - $_.T).TotalSeconds -le $span -and $null -ne $_.Fps })
    $maxFps = [Math]::Max(35.0, [Math]::Max($target * 1.25, (($recent | Measure-Object Fps -Maximum).Maximum) * 1.1))
    $y = { param($v) $bottom - ($bottom - $top) * [Math]::Min(1.0, $v / $maxFps) }
    $grid = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(52, 56, 64)), 1
    $text = New-Object System.Drawing.SolidBrush $dim
    $small = New-Object System.Drawing.Font 'Segoe UI', 8
    foreach ($v in 0, 15, 30, 45, 60, 90, 120) {
        if ($v -gt $maxFps) { continue }
        $yy = & $y $v
        $g.DrawLine($grid, $left, $yy, $right, $yy)
        $g.DrawString("$v", $small, $text, 6, $yy - 7)
    }
    for ($s = 0; $s -le $span; $s += $step) {
        $xx = $left + ($right - $left) * (1 - $s / $span)
        $g.DrawLine($grid, $xx, $top, $xx, $h - 20)
        $label = if ($s -eq 0) { 'now' } elseif ($s % 60 -eq 0) { "-$([int]($s / 60)) min" } else { "-$s s" }
        $g.DrawString($label, $small, $text, $xx - 14, $h - 18)
    }
    $g.DrawString('fps', $small, $text, 6, 3)
    $g.DrawString('ms over 50', $small, $text, $right - 30, 3)
    foreach ($v in 50, 100, 250) {
        $yy = $bottom - ($bottom - $top) * $v / 250.0
        $g.DrawString("$v", $small, $text, $right + 8, $yy - 7)
    }
    if ($target -gt 0) {
        $tp = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(110, 116, 126)), 1
        $tp.DashStyle = 'Dash'
        $g.DrawLine($tp, $left, (& $y $target), $right, (& $y $target))
    }
    $red = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(230, 90, 90)), 2
    foreach ($l in $M.Long) {
        if (($now - $l.T).TotalSeconds -gt $span -or $null -eq $l.Ms) { continue }
        $xx = & $x $l.T
        $g.DrawLine($red, $xx, $bottom, $xx, $bottom - ($bottom - $top) * [Math]::Min(1.0, $l.Ms / 250.0))
    }
    if ($recent.Count -ge 2) {
        $pts = $recent | ForEach-Object { New-Object System.Drawing.PointF ([single](& $x $_.T)), ([single](& $y $_.Fps)) }
        $g.DrawLines((New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(110, 220, 140)), 2), [System.Drawing.PointF[]]$pts)
    }
    $blue = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(120, 190, 255)), 1
    foreach ($e in $M.Events.Values) {
        if ($e.Kind -ne 'MARK' -or ($now - $e.First).TotalSeconds -gt $span) { continue }
        $xx = & $x $e.First
        $g.DrawLine($blue, $xx, $top, $xx, $h - 20)
    }
    # The strip: CPU and GPU percent.
    $st = $h - $strip - 16; $sb = $h - 22
    $g.DrawLine($grid, $left, $st, $right, $st)
    $g.DrawString('CPU', $small, (New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(120, 170, 255))), 6, $st)
    $g.DrawString('GPU', $small, (New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 170, 90))), 6, $st + 16)
    $samples = @($M.Samples | Where-Object { ($now - $_.T).TotalSeconds -le $span })
    foreach ($series in @(@('Cpu', [System.Drawing.Color]::FromArgb(120, 170, 255)), @('Gpu', [System.Drawing.Color]::FromArgb(255, 170, 90)))) {
        $pts = @($samples | Where-Object { $null -ne $_.($series[0]) } | ForEach-Object {
                New-Object System.Drawing.PointF ([single](& $x $_.T)), ([single]($sb - ($sb - $st) * [Math]::Min(1.0, $_.($series[0]) / 100.0))) })
        if ($pts.Count -ge 2) { $g.DrawLines((New-Object System.Drawing.Pen $series[1], 1.5), [System.Drawing.PointF[]]$pts) }
    }
    $g.Dispose()
    $old = $graph.Image
    $graph.Image = $bmp
    if ($old) { $old.Dispose() }
}

function Update-Tiles {
    $M = $script:M
    $n = $M.Now
    $tile['fps'].Text = Format-N $n.Fps
    $tile['frame ms'].Text = Format-N $n.Ms
    $long = $M.Long.Count
    $recent = @($M.Long | Where-Object { ((Get-Date) - $_.T).TotalSeconds -le 60 }).Count
    $tile['drops'].Text = "$long ($recent last min)"
    $tile['CPU'].Text = if ($null -ne $n.Cpu) { (Format-N $n.Cpu 'N0') + '%' } else { '-' }
    $tile['GPU'].Text = if ($null -ne $n.Gpu) { (Format-N $n.Gpu 'N0') + '%' } else { '-' }
    $tile['memory'].Text = if ($null -ne $n.Ws) { '{0} GB / {1} GB' -f (Format-N ($n.Ws / 1024)), (Format-N ($n.GpuMb / 1024)) } else { '-' }
    $status = if ($null -eq $M.Proc) { 'waiting' } elseif ($M.Exited) { 'ended' } elseif ($M.Stalled) { 'STALLED' } else { 'running' }
    $tile['status'].Text = $status
    $tile['status'].ForeColor = if ($status -eq 'STALLED') { $kindColor['STALL'] } else { $fg }
    $bad = @($M.Events.Values | Where-Object { $_.Kind -in 'CRASH', 'PANIC', 'GPU LOST' }).Count
    if ($bad -gt 0) { $tile['status'].Text = "$status, $bad crash"; $tile['status'].ForeColor = $kindColor['CRASH'] }
    $source.Text = if ($M.Path) { "log: $($M.Path)" } else { 'waiting for a log: start the game with run.ps1, or set PROJECT_LOG_FILE' }
}

$script:tick = 0
$script:lastReport = Get-Date
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 250
$timer.Add_Tick({
    try {
        $script:tick++
        $M = $script:M
        # A newer run's log: report the one before, then follow the new one.
        if ($script:tick % 8 -eq 1) {
            $newest = Find-Log
            if ($newest -and $newest -ne $M.Path) {
                if ($M.Path) { [void](Write-Report) }
                $script:M = New-Model $newest
                $M = $script:M
            }
        }
        Read-Log
        if ($script:tick % 4 -eq 0) { Read-Process }
        if ($M.Changed -and $script:tick % 2 -eq 0) {
            $M.Changed = $false
            Update-Tiles
            Update-List
        }
        if ($script:tick % 4 -eq 2) { Draw-Graph }
        if (((Get-Date) - $script:lastReport).TotalSeconds -ge 5) {
            $script:lastReport = Get-Date
            [void](Write-Report)
        }
        if ($CloseAfter -gt 0 -and $script:tick * 0.25 -ge $CloseAfter) {
            if ($Snapshot) {
                $shot = New-Object System.Drawing.Bitmap $form.Width, $form.Height
                $form.DrawToBitmap($shot, (New-Object System.Drawing.Rectangle 0, 0, $form.Width, $form.Height))
                $shot.Save($Snapshot, [System.Drawing.Imaging.ImageFormat]::Png)
                $shot.Dispose()
            }
            $form.Close()
        }
    } catch {
        $source.Text = "monitor error: $($_.Exception.Message)"
        if ($CloseAfter -gt 0) { [Console]::Error.WriteLine("monitor error: $($_.Exception.Message) at $($_.InvocationInfo.ScriptLineNumber)") }
    }
})
$form.Add_FormClosing({ $timer.Stop(); try { [void](Write-Report) } catch { } })
$timer.Start()
Update-Tiles
[void]$form.ShowDialog()
