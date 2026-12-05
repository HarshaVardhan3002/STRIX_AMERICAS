<#
.SYNOPSIS
Checks a GitHub repository's open pull requests or issues and writes a Markdown report.

.DESCRIPTION
Two modes.

-Mode prs (default): for every open pull request
  1. Safety scan, before anything of the PR runs: flags changes to build.rs, macro crates,
     Cargo.toml / Cargo.lock dependencies, scripts, workflows and xtask, added binary files,
     and new network calls. A flagged PR goes no further unless its number is in -Allow.
  2. With -Build: fetches it into its own worktree, merges it onto -Base (conflicts are
     reported), then runs a release build, clippy, the tests and `cargo xtask policy`.
  3. With -Bench: runs the locked-spot benchmark (scripts\bench.ps1) -Runs times for the
     PR and for -Base, each with its own shader cache, compares the frame rates, scans the
     play log for device removals, panics and refused pipelines, and records peak memory.
  The scripts the benchmark runs are always this checkout's own, never the PR's.

-Mode issues: reads every open issue (and its comments), sorts it by the signature of the
  problem (device removed, out of memory, paging stutter, shader/pipeline, launcher, ...),
  pulls out the reporter's hardware, groups duplicates, and adds the known advice for each
  signature. Nothing is posted to GitHub.

A pull request is someone else's code: -Build compiles it (build scripts and macros run on
this PC) and -Bench runs it. Read the diff of anything the scan flags before allowing it.

Results are kept under -Root; a PR whose head has not changed is not checked again unless
-Again is given.

.EXAMPLE
.\scripts\pr-check.ps1                                  # scan the fork's PRs, report only
.\scripts\pr-check.ps1 -Build -Bench -Spots C:\path\ab_spots.toml
.\scripts\pr-check.ps1 -Repo ReTerryDavis/ReVIctory -Only 41,48
.\scripts\pr-check.ps1 -Mode issues
#>
param(
    [ValidateSet('prs', 'issues')][string]$Mode = 'prs',
    [string]$Repo = 'VGLALALA/ReVictory-RDNA3',
    [string]$Base = 'main',
    [int[]]$Only,
    [int[]]$Allow,
    [switch]$Build,
    [switch]$Bench,
    [string]$Spots,
    [int]$Runs = 2,
    [string]$GameExe = 'D:\game\the title's executable',
    [string]$Root = "$env:LOCALAPPDATA\revictory\pr-check",
    [switch]$Again
)

# Continue: native tools (git, cargo) write progress to stderr, which Windows PowerShell 5.1
# turns into errors; their exit codes are checked instead.
$ErrorActionPreference = 'Continue'
$repoDir = Split-Path $PSScriptRoot -Parent
New-Item -ItemType Directory -Force $Root | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'

# ---------------------------------------------------------------- GitHub API
function Invoke-Gh([string]$Path) {
    $headers = @{ 'User-Agent' = 'revictory-pr-check'; 'Accept' = 'application/vnd.github+json' }
    if ($env:GITHUB_TOKEN) { $headers['Authorization'] = "Bearer $env:GITHUB_TOKEN" }
    $all = @()
    $url = if ($Path -match '^https://') { $Path } else { "https://api.github.com/$Path" }
    while ($url) {
        $r = Invoke-WebRequest -Uri $url -Headers $headers -UseBasicParsing
        $page = $r.Content | ConvertFrom-Json
        $all += @($page)
        $url = $null
        if ($r.Headers['Link'] -match '<([^>]+)>;\s*rel="next"') { $url = $Matches[1] }
    }
    $all
}

function Write-Report([string]$Name, [string[]]$Lines) {
    $path = Join-Path $Root "$Name-$stamp.md"
    $Lines | Set-Content -Encoding utf8 $path
    Write-Host "Report: $path" -ForegroundColor Green
    $path
}

function Esc([string]$s) { ($s -replace '\|', '\|' -replace '\r?\n', ' ').Trim() }

# ---------------------------------------------------------------- issues
if ($Mode -eq 'issues') {
    # Signature -> (pattern over title, body and comments; advice).
    $signatures = [ordered]@{
        'device removed'        = @('887A0005|887A0006|887A0001|device (was )?removed|DXGI_ERROR_DEVICE|TDR|driver (reset|timeout|crash)',
                                    'Ask for a run with VICTORY_D3D12_DEBUG=1 in victory-diag.exe; then one change per run: VICTORY_PORT_CONSTANTS=0, VICTORY_RELAY=0, VICTORY_CARD_BUFFERS=0. Older drivers lack ID3D12Device13 (E_NOINTERFACE in the log).')
        'known crash code'      = @('\+0x(3e42541|247af2d|2219650|2237178|2237320|1ce6e13|29defb1|2215c35|23cf683)|amdxc64|WaterTarget|0xC0000409|-1073740791|-1073741819|-2147483645',
                                    'A known crash: ask for `victory zip-logs` (its summary.txt names the cause and the fix). amdxc64 on RX 9000: newest build + delete the shader cache.')
        'out of memory'         = @('out of memory|ERROR_NO_SYSTEM_RESOURCES|0x8007000E|E_OUTOFMEMORY|commit|page ?file|paging file',
                                    '32 GB RAM is the floor; page file System managed or 32 GB+ on an SSD. Check the log for "commit valve engaged again".')
        'stutter / paging'      = @('stutter|freez|hitch|spike|1% low|frame ?time|sawtooth|every \d+ sec',
                                    'Usually RAM paging (worse with ray tracing, ~4 GB more). Ask for RAM size, page file, drive type and the "commit valve" lines.')
        'ray tracing'           = @('\bRT\b|ray[- ]?trac|BVH',
                                    'Ray tracing adds ~4 GB of memory and costs ~30% fps on an RX 7900 XTX.')
        'black / missing visuals' = @('black (screen|texture|shad)|missing (texture|geometry|shad)|purple|green car|confetti|flicker|invisible',
                                    'Ask for a screenshot and whether the shader cache was rebuilt after the update (the "warm" step).')
        'shader / pipeline'     = @('translat\w* (shader|stuck|only)|pipelines? (fail|refused|missing)|0 (pipelines|made)|\bwarm\b|known-shaders|host-pipelines',
                                    'Ask for the play log lines with "pipeline" and "refused"; a stale cache can be cleared with the launcher.')
        'crash on start'        = @("won'?t start|doesn'?t start|crash(es)? (on|at) (start|launch|boot)|closes immediately|nothing happens|0xc0000",
                                    'Ask for the newest play-*.log and the launcher log; check the game folder holds the title's executable.')
        'launcher / settings'   = @('launcher (crash|error|close|won|does)|launch error|victory\.toml|missing exe|F1 menu|overlay|setting (does|is) not|UI (alignment|scale)',
                                    'Launcher issue: ask for the launcher log and victory.toml.')
        'performance'           = @('\d+\s*-?\s*\d*\s*fps|\bslow\b|low frame|performance (is|drops)',
                                    'Ask for GPU, CPU, resolution/upscaler and a bench.ps1 run at a fixed spot.')
        'DLSS / ZLUDA (removed)'= @('DLSS|ZLUDA|nvngx|frame ?gen',
                                    'DLSS 5 / DLSS-G via ZLUDA were removed (frame-time cost); FSR is the supported path.')
    }
    $hwPattern = '(RTX ?\d{4}( ?(Ti|Super))?|GTX ?\d{3,4}|RX ?\d{4}( ?(XTX|XT|GRE))?|Arc ?[AB]\d{3}|Ryzen ?\d ?\d{4}X?3?D?|Core ?(Ultra ?)?i?\d[- ]?\d{4,5}[A-Z]*|\d{2,3} ?GB( (RAM|DDR\d))?)'

    $issues = @(Invoke-Gh "repos/$Repo/issues?state=open&per_page=100" | Where-Object { -not $_.pull_request })
    if ($Only) { $issues = $issues | Where-Object { $Only -contains $_.number } }
    Write-Host "$($issues.Count) open issues in $Repo" -ForegroundColor Cyan
    $rows = foreach ($i in $issues) {
        $text = "$($i.title)`n$($i.body)"
        if ($i.comments -gt 0) {
            $text += "`n" + ((Invoke-Gh $i.comments_url | ForEach-Object body) -join "`n")
        }
        $hits = @($signatures.Keys | Where-Object { $text -match $signatures[$_][0] })
        $hw = @([regex]::Matches($text, $hwPattern, 'IgnoreCase') | ForEach-Object { $_.Value.Trim() } | Select-Object -Unique)
        [pscustomobject]@{
            Number = $i.number; Title = $i.title; Url = $i.html_url; Author = $i.user.login
            Age = [int]((Get-Date) - [datetime]$i.created_at).TotalDays
            Signatures = if ($hits) { $hits } else { @('unsorted') }
            Hardware = $hw; HasLog = [bool]($text -match 'play-\d{8}|\.log\b|gist\.github|```')
            Labels = @($i.labels | ForEach-Object name)
        }
    }
    $lines = @("# Open issues in $Repo ($(Get-Date -Format 'yyyy-MM-dd HH:mm'))", '',
        "$($rows.Count) open issues. Nothing was posted to GitHub.", '',
        '| # | Title | Signatures | Hardware | Log | Age (d) |', '|---|---|---|---|---|---|')
    foreach ($r in $rows | Sort-Object Number -Descending) {
        $lines += "| [#$($r.Number)]($($r.Url)) | $(Esc $r.Title) | $($r.Signatures -join ', ') | $(Esc ($r.Hardware -join ', ')) | $(if ($r.HasLog) { 'yes' } else { '**no**' }) | $($r.Age) |"
    }
    $lines += '', '## By signature', ''
    foreach ($s in @($signatures.Keys) + 'unsorted') {
        $group = @($rows | Where-Object { $_.Signatures -contains $s })
        if (-not $group) { continue }
        $lines += "### $s ($($group.Count))", ''
        if ($signatures.Contains($s)) { $lines += "Advice: $($signatures[$s][1])", '' }
        $lines += ($group | ForEach-Object { "- [#$($_.Number)]($($_.Url)) $(Esc $_.Title)" }), ''
    }
    $noLog = @($rows | Where-Object { -not $_.HasLog })
    if ($noLog) { $lines += "## Missing a play log ($($noLog.Count))", ''; foreach ($g in $noLog) { $lines += "- [#$($g.Number)]($($g.Url)) $(Esc $g.Title)" } }
    Write-Report 'issues' $lines | Out-Null
    exit 0
}

# ---------------------------------------------------------------- pull requests
$riskyPath = @(
    '(^|/)build\.rs$', '(^|/)Cargo\.(toml|lock)$', '^\.github/', '^scripts/', '^xtask/', '^\.cargo/',
    'rust-toolchain', '\.(ps1|psm1|cmd|bat|sh|py|vbs|js)$',
    '\.(exe|dll|sys|bin|zip|7z|rar|msi|pdb|lib|a|so|dylib|png|jpe?g|dds|ico)$'
)
$riskyPatch = 'proc[-_]macro|Invoke-WebRequest|Invoke-RestMethod|URLDownloadToFile|WinHttp|reqwest|ureq|curl\s|wget\s|Start-Process|std::process::Command|https?://(?!github\.com/VGLALALA|github\.com/ReTerryDavis)'

function Get-Risk($files) {
    $why = @()
    foreach ($f in $files) {
        foreach ($p in $riskyPath) { if ($f.filename -match $p) { $why += "$($f.filename) ($($f.status))"; break } }
        if ($f.patch) {
            $added = ($f.patch -split "`n" | Where-Object { $_ -match '^\+' -and $_ -notmatch '^\+\+\+' }) -join "`n"
            $m = [regex]::Matches($added, $riskyPatch)
            if ($m.Count) { $why += "$($f.filename): adds '$(($m | ForEach-Object Value | Select-Object -Unique) -join "', '")'" }
        } elseif ($f.status -ne 'removed' -and $f.changes -gt 0) {
            $why += "$($f.filename): no text diff (binary or too large)"
        }
    }
    $why | Select-Object -Unique
}

function Invoke-Logged([string]$Name, [string]$Dir, [string]$Command) {
    $log = Join-Path $Dir "$Name.log"
    cmd /c "cd /d `"$Dir`" && $Command > `"$log`" 2>&1"
    [pscustomobject]@{ Ok = ($LASTEXITCODE -eq 0); Log = $log }
}

function Wait-GameFree {
    while (Get-Process victory -ErrorAction SilentlyContinue) {
        Write-Host 'A game is running; waiting for it to close...' -ForegroundColor Yellow
        Start-Sleep -Seconds 20
    }
}

function Invoke-Bench([string]$Dir, [string]$Tag) {
    # Always this checkout's benchmark scripts, never the PR's.
    Copy-Item (Join-Path $repoDir 'scripts\*.ps1') (Join-Path $Dir 'scripts') -Force
    $results = @()
    for ($r = 1; $r -le $Runs; $r++) {
        Wait-GameFree
        $cache = Join-Path $Root "cache-$Tag"
        $out = Join-Path $Root "bench-$Tag-$r.txt"
        $one = Join-Path $Root "bench-$Tag-$r.ps1"
        @"
`$env:VICTORY_CACHE_DIR = '$cache'
`$env:VICTORY_GAME_DIR = '$(Split-Path $GameExe)'
Set-Location '$Dir'
& .\scripts\bench.ps1 -Exe '$GameExe' -Config '$Spots' -Build release
"@ | Set-Content $one
        $peak = 0
        $job = Start-Job { param($o) $p = 0; while ($true) { $g = Get-Process victory -ErrorAction SilentlyContinue | Sort-Object PrivateMemorySize64 -Descending | Select-Object -First 1; if ($g) { $p = [math]::Max($p, $g.PrivateMemorySize64) }; Set-Content $o $p; Start-Sleep 1 } } -ArgumentList "$out.mem"
        cmd /c "powershell -NoProfile -ExecutionPolicy Bypass -File `"$one`" > `"$out`" 2>&1"
        Stop-Job $job; Remove-Job $job
        if (Test-Path "$out.mem") { $peak = [int64](Get-Content "$out.mem") }
        $logPath = (Select-String $out -Pattern 'Log: (.+\.log)' | Select-Object -First 1).Matches.Groups[1].Value
        $fps = @{}
        $bad = @()
        if ($logPath -and (Test-Path $logPath)) {
            Select-String $logPath -Pattern 'BENCH_SPOT_END spot=(\S+).*avg_fps=([\d.]+)' | ForEach-Object { $fps[$_.Matches.Groups[1].Value] = [double]$_.Matches.Groups[2].Value }
            $bad = @(Select-String $logPath -Pattern 'device removed|DEVICE_REMOVED|panicked|refused by the driver|pipeline .*refused|\bERROR\b' | Select-Object -First 5 | ForEach-Object { $_.Line.Substring(0, [math]::Min(160, $_.Line.Length)) })
        }
        $results += [pscustomobject]@{ Fps = $fps; Bad = $bad; PeakMB = [int]($peak / 1MB); Log = $logPath }
    }
    $results
}

$prs = @(Invoke-Gh "repos/$Repo/pulls?state=open&per_page=100")
if ($Only) { $prs = $prs | Where-Object { $Only -contains $_.number } }
Write-Host "$($prs.Count) open pull requests in $Repo" -ForegroundColor Cyan
$statePath = Join-Path $Root 'state.json'
$state = @{}
if (Test-Path $statePath) { (Get-Content $statePath -Raw | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $state[$_.Name] = $_.Value } }

if ($Bench -and -not $Spots) { throw '-Bench needs -Spots <bench TOML with the locked spots>' }
if ($Bench) { $Build = $true }
$baseFps = $null
$remote = "https://github.com/$Repo.git"
$targetDir = Join-Path $Root 'target'

$rows = foreach ($pr in $prs | Sort-Object number) {
    $n = $pr.number
    $key = "$n"
    if (-not $Again -and $state.ContainsKey($key) -and $state[$key].head -eq $pr.head.sha) {
        Write-Host "#$n unchanged since the last check; skipped (use -Again)." -ForegroundColor DarkGray
        $state[$key].row
        continue
    }
    Write-Host "#$n $($pr.title)" -ForegroundColor Cyan
    $files = @(Invoke-Gh "repos/$Repo/pulls/$n/files?per_page=100")
    $risk = @(Get-Risk $files)
    $row = [ordered]@{
        Number = $n; Title = $pr.title; Url = $pr.html_url; Author = $pr.user.login; Head = $pr.head.sha.Substring(0, 8)
        Files = $files.Count; Added = $pr.additions; Removed = $pr.deletions
        Risk = $risk; Merge = '-'; Build = '-'; Clippy = '-'; Tests = '-'; Policy = '-'; Bench = '-'; Problems = '-'; Verdict = ''
    }
    if (-not $pr.additions) { $row.Added = ($files | Measure-Object additions -Sum).Sum; $row.Removed = ($files | Measure-Object deletions -Sum).Sum }

    $allowed = (-not $risk) -or ($Allow -contains $n)
    if ($Build -and $allowed) {
        $wt = Join-Path $Root "pr-$n"
        if (Test-Path $wt) { cmd /c "git -C `"$repoDir`" worktree remove --force `"$wt`" 2>nul" | Out-Null; Remove-Item -Recurse -Force $wt -ErrorAction SilentlyContinue }
        git -C $repoDir fetch --quiet $remote "+refs/pull/$n/head:refs/pr-check/pr-$n" "+refs/heads/$($Base):refs/pr-check/base"
        git -C $repoDir worktree add --quiet --detach $wt refs/pr-check/base
        cmd /c "git -C `"$wt`" -c user.name=pr-check -c user.email=pr-check@localhost merge --quiet --no-edit refs/pr-check/pr-$n >nul 2>&1"
        if ($LASTEXITCODE -ne 0) {
            $row.Merge = 'conflict'
            cmd /c "git -C `"$wt`" merge --abort 2>nul"
        } else {
            $row.Merge = 'clean'
            $env:CARGO_TARGET_DIR = $targetDir
            $row.Build = if ((Invoke-Logged 'build' $wt 'cargo build --release --locked -p victory').Ok) { 'ok' } else { '**fail**' }
            if ($row.Build -eq 'ok') {
                $row.Clippy = if ((Invoke-Logged 'clippy' $wt 'cargo clippy --workspace --all-targets --locked -- -D warnings').Ok) { 'ok' } else { '**warn**' }
                $row.Tests = if ((Invoke-Logged 'test' $wt 'cargo test --workspace --locked').Ok) { 'ok' } else { '**fail**' }
                $row.Policy = if ((Invoke-Logged 'policy' $wt 'cargo xtask policy').Ok) { 'ok' } else { '**fail**' }
            }
            Remove-Item Env:CARGO_TARGET_DIR
            if ($Bench -and $row.Build -eq 'ok') {
                if (-not $baseFps) {
                    $baseWt = Join-Path $Root 'base'
                    if (Test-Path $baseWt) { cmd /c "git -C `"$repoDir`" worktree remove --force `"$baseWt`" 2>nul" | Out-Null; Remove-Item -Recurse -Force $baseWt -ErrorAction SilentlyContinue }
                    git -C $repoDir worktree add --quiet --detach $baseWt refs/pr-check/base
                    $baseFps = Invoke-Bench $baseWt 'base'
                }
                $mine = Invoke-Bench $wt "pr-$n"
                $parts = foreach ($spot in ($baseFps[0].Fps.Keys | Sort-Object)) {
                    $b = ($baseFps | ForEach-Object { $_.Fps[$spot] } | Measure-Object -Average).Average
                    $p = ($mine | ForEach-Object { $_.Fps[$spot] } | Measure-Object -Average).Average
                    if ($b -and $p) { '{0} {1:N1}->{2:N1} ({3:+0.0;-0.0})' -f $spot, $b, $p, ($p - $b) }
                }
                $row.Bench = ($parts -join '; ') + (" ; peak RAM {0} MB vs {1} MB" -f ($mine | Measure-Object PeakMB -Maximum).Maximum, ($baseFps | Measure-Object PeakMB -Maximum).Maximum)
                $issues = @($mine | ForEach-Object Bad | Select-Object -Unique)
                $row.Problems = if ($issues) { $issues -join ' / ' } else { 'none' }
            }
        }
    }
    $row.Verdict = if ($risk -and -not ($Allow -contains $n)) { 'needs review (flagged)' }
        elseif ($row.Merge -eq 'conflict') { 'conflicts' }
        elseif ($row.Build -match 'fail' -or $row.Tests -match 'fail' -or $row.Policy -match 'fail') { 'broken' }
        elseif ($row.Problems -notin '-', 'none') { 'crashes/errors in game' }
        elseif ($row.Bench -match '\(-([1-9]|0\.[6-9])') { 'regression' }
        elseif ($Build) { 'good' } else { 'scanned' }
    $obj = [pscustomobject]$row
    $state[$key] = @{ head = $pr.head.sha; row = $obj }
    $obj
}
$state | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 $statePath

$lines = @("# Open pull requests in $Repo ($(Get-Date -Format 'yyyy-MM-dd HH:mm'))", '',
    "Base: ``$Base``. Build: $([bool]$Build). Bench: $([bool]$Bench) ($Runs runs each; noise about 0.5 fps).", '',
    '| PR | Title | Author | Size | Merge | Build | Clippy | Tests | Policy | Bench | Verdict |',
    '|---|---|---|---|---|---|---|---|---|---|---|')
foreach ($r in $rows) {
    $lines += "| [#$($r.Number)]($($r.Url)) | $(Esc $r.Title) | $($r.Author) | $($r.Files) files +$($r.Added)/-$($r.Removed) | $($r.Merge) | $($r.Build) | $($r.Clippy) | $($r.Tests) | $($r.Policy) | $(Esc $r.Bench) | **$($r.Verdict)** |"
}
$flagged = @($rows | Where-Object { $_.Risk })
if ($flagged) {
    $lines += '', '## Flagged by the safety scan', '', 'Read these diffs before passing the number to -Allow.', ''
    foreach ($r in $flagged) { $lines += "### [#$($r.Number)]($($r.Url)) $(Esc $r.Title)", ''; $lines += ($r.Risk | ForEach-Object { "- $_" }); $lines += '' }
}
$errs = @($rows | Where-Object { $_.Problems -notin '-', 'none' })
if ($errs) { $lines += '## Errors in game', ''; $lines += ($errs | ForEach-Object { "- #$($_.Number): $(Esc $_.Problems)" }) }
Write-Report 'prs' $lines | Out-Null
