# Shared by the Windows scripts (run.ps1, build.ps1, setup.ps1, update.ps1):
# the checkout, run.conf, and starting project.exe with its output in a log.
# Dot-source it: . "$PSScriptRoot\tools\env.ps1"
# Works in Windows PowerShell 5.1 and PowerShell 7.

$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$state = Join-Path $root 'local'

# KEY=value lines of a run.conf-style file, in order, the last of a name
# winning (as bash's `source` has it). Plain values only: no $VAR expansion.
# 'quoted' and "quoted" values keep their spaces; an unquoted one ends at
# whitespace, and # starts a comment.
function Read-Conf([string]$Path) {
    $conf = [ordered]@{}
    if (-not (Test-Path -LiteralPath $Path)) { return $conf }
    foreach ($line in [System.IO.File]::ReadAllLines($Path)) {
        if ($line -match '^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)=(.*)$') {
            $name = $Matches[1]
            $rest = $Matches[2]
            if ($rest -match "^'([^']*)'") { $value = $Matches[1] }
            elseif ($rest -match '^"([^"]*)"') { $value = $Matches[1] }
            elseif ($rest -match '^([^\s#]*)') { $value = $Matches[1] }
            else { $value = '' }
            if ($conf.Contains($name)) { $conf.Remove($name) }
            $conf[$name] = $value
        }
    }
    return $conf
}

$launcher = @'
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class ProjectLauncher {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SetEnvironmentVariableW(string name, string value);
    [DllImport("kernel32.dll")]
    static extern uint SetThreadExecutionState(uint flags);
    const uint ES_CONTINUOUS = 0x80000000, ES_SYSTEM_REQUIRED = 1, ES_DISPLAY_REQUIRED = 2;

    // Sets a variable of this process, for project.exe to inherit. An empty
    // value stays set and empty, as bash's `export NAME=` has it ($env: and
    // .NET would remove it).
    public static void Set(string name, string value) {
        if (!SetEnvironmentVariableW(name, value)) {
            throw new System.ComponentModel.Win32Exception();
        }
    }

    // One argument as CommandLineToArgvW reads it back.
    public static string Quote(string arg) {
        if (arg.Length > 0 && arg.IndexOfAny(new[] { ' ', '\t', '"' }) < 0) return arg;
        var quoted = new StringBuilder("\"");
        int slashes = 0;
        foreach (char c in arg) {
            if (c == '\\') { slashes++; continue; }
            quoted.Append('\\', c == '"' ? slashes * 2 + 1 : slashes);
            quoted.Append(c);
            slashes = 0;
        }
        quoted.Append('\\', slashes * 2);
        quoted.Append('"');
        return quoted.ToString();
    }

    // Runs exe in this console with its output and errors shown and written
    // to log as they come (bytes as they are), the PC kept awake and its
    // screen on meanwhile; returns the exit code. The environment is this
    // process's own, inherited as it is.
    public static int Run(string exe, string[] args, string dir, string log) {
        var line = new StringBuilder();
        foreach (var a in args) { if (line.Length > 0) line.Append(' '); line.Append(Quote(a)); }
        var info = new ProcessStartInfo(exe, line.ToString());
        info.UseShellExecute = false;
        info.WorkingDirectory = dir;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        try {
            using (var file = new FileStream(log, FileMode.Create, FileAccess.Write, FileShare.ReadWrite))
            using (var p = Process.Start(info)) {
                var gate = new object();
                var output = Pump(p.StandardOutput.BaseStream, Console.OpenStandardOutput(), file, gate);
                var errors = Pump(p.StandardError.BaseStream, Console.OpenStandardError(), file, gate);
                p.WaitForExit();
                output.Join();
                errors.Join();
                return p.ExitCode;
            }
        } finally {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }

    static Thread Pump(Stream from, Stream shown, Stream file, object gate) {
        var t = new Thread(() => {
            var buffer = new byte[16384];
            int n;
            while ((n = from.Read(buffer, 0, buffer.Length)) > 0) {
                lock (gate) {
                    try { shown.Write(buffer, 0, n); shown.Flush(); } catch (IOException) { }
                    file.Write(buffer, 0, n);
                    file.Flush();
                }
            }
        });
        t.IsBackground = true;
        t.Start();
        return t;
    }
}
'@
if (-not ('ProjectLauncher' -as [type])) { Add-Type -TypeDefinition $launcher }

# Sets NAME for project.exe (empty stays set: see ProjectLauncher.Set).
function Set-Setting([string]$Name, [string]$Value) {
    [ProjectLauncher]::Set($Name, $Value)
}

# Megabytes of RAM free now and of commit charge left (RAM plus page file):
# the title's physical pages are sections, which count against the second.
function Get-MemoryState {
    $os = Get-CimInstance Win32_OperatingSystem
    [pscustomobject]@{
        TotalMb      = [int]($os.TotalVisibleMemorySize / 1024)
        AvailableMb  = [int]($os.FreePhysicalMemory / 1024)
        CommitLeftMb = [int]($os.FreeVirtualMemory / 1024)
        CommitMb     = [int]($os.TotalVirtualMemorySize / 1024)
    }
}
