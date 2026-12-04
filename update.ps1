# Merges the latest upstream main into the current branch, then builds
# (update.sh's counterpart). The title's saves are backed up first, outside
# local\.
# usage: .\update.ps1            (UPSTREAM=remote and BRANCH=name to change them)
. (Join-Path $PSScriptRoot 'tools\env.ps1')
# Each git step's exit code is checked; what git says on its error output
# (progress, "not a git repository") is not an error of this script.
$ErrorActionPreference = 'Continue'
Set-Location $root
if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Write-Host 'no git: install Git for Windows first'; exit 1 }
& git rev-parse --is-inside-work-tree 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { Write-Host 'not a git checkout; download the repository with git first'; exit 1 }
$upstream = if ($env:UPSTREAM) { $env:UPSTREAM } else { 'origin' }
$branch = if ($env:BRANCH) { $env:BRANCH } else { 'main' }
$current = & git branch --show-current
if (-not $current) { Write-Host 'not on a branch: git switch <branch> first'; exit 1 }
& git diff --quiet HEAD
if ($LASTEXITCODE -ne 0) {
    Write-Host 'uncommitted changes; commit or stash them first:'
    & git status --short --untracked-files=no
    exit 1
}
Write-Host "Fetching $upstream/$branch..."
& git fetch $upstream $branch
if ($LASTEXITCODE -ne 0) { exit 1 }
$new = [int](& git rev-list --count 'HEAD..FETCH_HEAD')
if ($new -eq 0) {
    Write-Host "$current already has everything in $upstream/$branch."
} else {
    Write-Host "$new new commits:"
    & git log --format='  %h %an: %s' 'HEAD..FETCH_HEAD'
    & (Join-Path $root 'tools\backup-saves.ps1')
    if (-not $?) { Write-Host 'saves: backup failed; not updating'; exit 1 }
    & git merge --no-edit FETCH_HEAD
    if ($LASTEXITCODE -ne 0) {
        & git merge --abort
        Write-Host "conflicts: merge undone, $current is as before. Merge by hand: git merge $upstream/$branch"
        exit 1
    }
}
Write-Host 'Building...'
& (Join-Path $root 'build.ps1')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host 'Done. Start the game with .\run.ps1 play'
