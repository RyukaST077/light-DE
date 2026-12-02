# Phase 0 round 5: large file open (S3, NFR-007) and terminal memory (S4, NFR-008)
# NOTE: keep this file ASCII-only. Windows PowerShell 5.1 reads BOM-less scripts as ANSI (Shift-JIS).
#
# Criteria (docs/01_Project_Design/01_Requirements.md):
#   NFR-007 open  : open a 10,000,000-byte UTF-8 file (LF, ~50 bytes/line, with Japanese) until editable,
#                   median <= 500 ms over >= 20 runs
#   NFR-008 term  : private working set increase of the IDE process caused by starting a cmd.exe terminal
#                   <= 10 MB (max of a 60 s idle window before vs after). Child process memory is recorded only.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File .\measure5.ps1                       # both scenarios
#   powershell -ExecutionPolicy Bypass -File .\measure5.ps1 -Scenario open -Runs 5 -IdleSeconds 15
#   powershell -ExecutionPolicy Bypass -File .\measure5.ps1 -Scenario term -TermRuns 1
#   cold file cache (elevated shell): -RamMap C:\tools\RAMMap64.exe

[CmdletBinding()]
param(
    [string[]]$Scenario = @('open', 'term'),
    [int]$Runs = 20,
    [int]$TermRuns = 3,
    [int]$SettleSeconds = 10,
    [int]$IdleSeconds = 60,
    # extra file sizes to record (bytes). 50,000,000 = the open limit (NFR-009 / BRL-001), recorded only
    [int64[]]$ExtraSizes = @(50000000),
    [string]$ExtraArgs = '--band 128',
    [string]$Shell = 'cmd.exe',
    [string]$RamMap = '',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$Scenario = @($Scenario | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$root = $PSScriptRoot
$exe = Join-Path $root 'target\release\phase0-probe.exe'
$resultsDir = Join-Path $root 'results'
$dataDir = Join-Path $root 'target\data'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$jsonl = Join-Path $resultsDir "phase0-r5-$stamp.jsonl"
$summaryPath = Join-Path $resultsDir "phase0-r5-$stamp.txt"
$tmpDir = Join-Path ([IO.Path]::GetTempPath()) "phase0-r5-$PID"
$utf8 = New-Object System.Text.UTF8Encoding($false)
$summary = New-Object System.Collections.Generic.List[string]
$logical = [Environment]::ProcessorCount
$mb = 1000000.0

New-Item -ItemType Directory -Force -Path $resultsDir, $dataDir, $tmpDir | Out-Null

Add-Type -Namespace P0 -Name User32 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PostMessageW(System.IntPtr hWnd, uint msg, System.IntPtr wp, System.IntPtr lp);
'@
$WM_APP_TERM_START = 0x8004

function Write-Record($obj) {
    [IO.File]::AppendAllText($jsonl, ($obj | ConvertTo-Json -Compress -Depth 6) + "`n", $utf8)
}
function Write-Summary([string]$line) {
    Write-Host $line
    $summary.Add($line)
}
function Get-Median([double[]]$xs) {
    $s = @($xs | Sort-Object); $n = $s.Count
    if ($n -eq 0) { return [double]::NaN }
    if ($n % 2 -eq 1) { return $s[($n - 1) / 2] }
    return ($s[$n / 2 - 1] + $s[$n / 2]) / 2
}
function Get-Percentile([double[]]$xs, [double]$p) {
    $s = @($xs | Sort-Object)
    if ($s.Count -eq 0) { return [double]::NaN }
    $k = [Math]::Ceiling($p / 100.0 * $s.Count) - 1
    if ($k -lt 0) { $k = 0 }
    return $s[$k]
}
function Format-Verdict([bool]$ok) { if ($ok) { 'PASS' } else { 'FAIL' } }

function Get-PrivateWorkingSet([int]$procId) {
    $p = Get-CimInstance -ClassName Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$procId"
    if ($null -eq $p) { return -1 }
    return [int64]$p.WorkingSetPrivate
}

function Start-Probe([string]$probeArgs) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = "--render dwrite-gdi --content empty $ExtraArgs $probeArgs"
    $psi.UseShellExecute = $false
    return [System.Diagnostics.Process]::Start($psi)
}

function Wait-Json([System.Diagnostics.Process]$proc, [string]$path, [int]$timeoutMs, [scriptblock]$until = { $true }) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        if (Test-Path $path) {
            $j = $null
            try { $j = Get-Content $path -Raw -Encoding UTF8 | ConvertFrom-Json } catch { }
            if ($j -and (& $until $j)) { return $j }
        }
        if ($proc.HasExited) { throw "probe exited ($($proc.ExitCode)) before writing $path" }
        Start-Sleep -Milliseconds 20
    }
    throw "timed out waiting for $path"
}

function Stop-Probe([System.Diagnostics.Process]$p) {
    if (-not $p.HasExited) {
        $p.CloseMainWindow() | Out-Null
        if (-not $p.WaitForExit(5000)) { $p.Kill() }
    }
}

# Idle window: max PWS of the probe (and of its child processes), average CPU of the probe
function Measure-Idle([System.Diagnostics.Process]$p, [int]$seconds) {
    $p.Refresh()
    $cpu0 = $p.TotalProcessorTime
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $max = [int64]0; $childMax = [int64]0; $children = @()
    while ($sw.Elapsed.TotalSeconds -lt $seconds) {
        $v = Get-PrivateWorkingSet $p.Id
        if ($v -gt $max) { $max = $v }
        $kids = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)")
        $sum = [int64]0
        foreach ($k in $kids) { $w = Get-PrivateWorkingSet $k.ProcessId; if ($w -gt 0) { $sum += $w } }
        if ($sum -gt $childMax) { $childMax = $sum; $children = @($kids | ForEach-Object { $_.Name }) }
        Start-Sleep -Milliseconds 1000
    }
    $p.Refresh()
    $cpuPct = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds / ($sw.Elapsed.TotalMilliseconds * $logical) * 100.0
    return @{
        pws_max_bytes = $max; children_pws_max_bytes = $childMax; children = $children
        cpu_pct = $cpuPct; commit_bytes = [int64]$p.PrivateMemorySize64; threads = $p.Threads.Count; handles = $p.HandleCount
    }
}

# S3 file: UTF-8 without BOM, LF, about 50 bytes per line, every other line has Japanese, exactly $size bytes
function New-TestFile([int64]$size) {
    $path = Join-Path $dataDir "s3-$size.txt"
    if ((Test-Path $path) -and (Get-Item $path).Length -eq $size) { return $path }
    $jp = -join [char[]](0x65E5, 0x672C, 0x8A9E, 0x306E, 0x30C6, 0x30B9, 0x30C8)   # 7 chars, 21 bytes
    $sb = New-Object System.Text.StringBuilder
    $bytes = [int64]0; $n = 0
    while ($true) {
        $n++
        if ($n % 2 -eq 0) { $line = ('{0:D7} let v = f({1}); // {2}' -f $n, ($n % 1000), $jp) }
        else { $line = ('{0:D7} fn line_{1}(x: u32) -> u32 {{ x + {2} }}' -f $n, ($n % 1000), ($n % 97)) }
        $len = $utf8.GetByteCount($line) + 1
        if ($bytes + $len + 60 -gt $size) { break }
        [void]$sb.Append($line).Append("`n")
        $bytes += $len
    }
    $rest = $size - $bytes - 1
    [void]$sb.Append(('x' * $rest)).Append("`n")
    $data = $utf8.GetBytes($sb.ToString())
    if ($data.Length -ne $size) { throw "generated $($data.Length) bytes, expected $size" }
    [IO.File]::WriteAllBytes($path, $data)
    return $path
}

# ---------------------------------------------------------------- build / environment
if (-not $SkipBuild) {
    Write-Host '== cargo build --release'
    $ErrorActionPreference = 'Continue'
    & cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
    $buildExit = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($buildExit -ne 0) { throw "cargo build failed ($buildExit)" }
}
if (-not (Test-Path $exe)) { throw "exe not found: $exe" }
$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$exeSize = (Get-Item $exe).Length
Write-Record @{ kind = 'env'; time = (Get-Date).ToString('o'); os = "$($os.Caption) $($os.Version)"; cpu = $cpu.Name; logical_cpus = $logical; exe_bytes = $exeSize; extra = $ExtraArgs }
Write-Summary "Phase 0 round 5 measurement  $stamp"
Write-Summary "OS   : $($os.Caption) $($os.Version)"
Write-Summary "CPU  : $($cpu.Name) ($logical logical)"
Write-Summary "args : --render dwrite-gdi --content empty $ExtraArgs"
Write-Summary ("exe  : {0:N0} bytes (NFR-003 <= 10,000,000 {1})" -f $exeSize, (Format-Verdict ($exeSize -le 10000000)))
Write-Summary ''

try {
# ---------------------------------------------------------------- S3: open
if ($Scenario -contains 'open') {
    $mode = if ($RamMap) { 'cold (standby list emptied)' } else { 'warm' }
    $sizes = @([int64]10000000) + @($ExtraSizes | Where-Object { $_ -ne 10000000 })
    Write-Summary "== S3 open: open start -> first screen of the file painted ($mode, $Runs runs, ms)"
    Write-Summary ('{0,12} {1,8} {2,8} {3,8} | {4,7} {5,7} {6,7} {7,7} {8,7} {9,7}  {10}' -f 'bytes', 'median', 'p95', 'max', 'thread', 'read', 'valid', 'eol', 'rope', 'recv', 'NFR-007')
    foreach ($size in $sizes) {
        $file = New-TestFile $size
        $report = Join-Path $tmpDir "open-$size.json"
        if (-not $RamMap) {   # warm-up (puts the exe and the file into the cache)
            if (Test-Path $report) { Remove-Item $report -Force }
            $p = Start-Probe "--open `"$file`" --open-report `"$report`" --exit-after-open"
            $p.WaitForExit(20000) | Out-Null
        }
        $rows = @()
        for ($i = 0; $i -lt $Runs; $i++) {
            if ($RamMap) { & $RamMap -Et | Out-Null; Start-Sleep -Milliseconds 500 }
            if (Test-Path $report) { Remove-Item $report -Force }
            $p = Start-Probe "--open `"$file`" --open-report `"$report`" --exit-after-open"
            if (-not $p.WaitForExit(20000)) { $p.Kill(); throw "probe hung (open $size)" }
            $j = Get-Content $report -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($j.error) { throw "open error ($size): $($j.error)" }
            $rows += $j
            Write-Record @{ kind = 'open'; mode = $mode; run = $i; size = $size; report = $j }
        }
        $t = [double[]]($rows | ForEach-Object { $_.ms_editable })
        $med = Get-Median $t
        $verdict = if ($size -eq 10000000) { Format-Verdict ($med -le 500) } else { '(record only)' }
        $m = { param($f) Get-Median ([double[]]($rows | ForEach-Object { $_.$f })) }
        Write-Summary ('{0,12:N0} {1,8:N1} {2,8:N1} {3,8:N1} | {4,7:N1} {5,7:N1} {6,7:N1} {7,7:N1} {8,7:N1} {9,7:N1}  {10}' -f $size, $med,
            (Get-Percentile $t 95), ($t | Measure-Object -Maximum).Maximum,
            (& $m 'ms_thread'), (& $m 'ms_read'), (& $m 'ms_validate'), (& $m 'ms_eol'), (& $m 'ms_rope'), (& $m 'ms_received'), $verdict)
        $last = $rows[-1]
        Write-Summary ('             lines {0:N0}, LF {1:N0}, CRLF {2:N0}, rope capacity {3:N0} bytes' -f $last.lines, $last.lf, $last.crlf, $last.rope_capacity)
    }
    Write-Summary '  columns thread..recv = median ms from the open start to the end of each step (cumulative)'
    Write-Summary ''

    # memory with the file open (recorded; NFR-002 does not cover S3)
    Write-Summary "== S3 idle with the file open: $IdleSeconds s window starting $SettleSeconds s after it is editable"
    Write-Summary ('{0,12} {1,10} {2,10} {3,9} {4,8}' -f 'bytes', 'PWS max', 'commit', 'CPU avg', 'threads')
    foreach ($size in $sizes) {
        $file = New-TestFile $size
        $report = Join-Path $tmpDir "open-idle-$size.json"
        if (Test-Path $report) { Remove-Item $report -Force }
        $p = Start-Probe "--open `"$file`" --open-report `"$report`""
        try {
            $j = Wait-Json $p $report 20000
            if ($j.error) { throw "open error ($size): $($j.error)" }
            Start-Sleep -Seconds $SettleSeconds
            $idle = Measure-Idle $p $IdleSeconds
            Write-Record @{ kind = 'open-idle'; size = $size; report = $j; idle = $idle }
            Write-Summary ('{0,12:N0} {1,8:N2}MB {2,8:N2}MB {3,8:N3}% {4,8}' -f $size, ($idle.pws_max_bytes / $mb), ($idle.commit_bytes / $mb), $idle.cpu_pct, $idle.threads)
        }
        finally { Stop-Probe $p }
    }
    Write-Summary ''
}

# ---------------------------------------------------------------- S4: terminal
if ($Scenario -contains 'term') {
    Write-Summary "== S4 terminal ($Shell): idle $IdleSeconds s before vs. after starting it ($TermRuns runs)"
    Write-Summary ('{0,3} {1,10} {2,10} {3,10} {4,10} {5,9} {6,9} {7,8} {8,8}  {9}' -f 'run', 'PWS before', 'PWS after', 'increase', 'children', 'CPU bef', 'CPU aft', 'prompt', 'threads', 'NFR-008')
    $incs = @()
    for ($i = 0; $i -lt $TermRuns; $i++) {
        $report = Join-Path $tmpDir "term-main.json"
        $treport = Join-Path $tmpDir "term.json"
        foreach ($f in @($report, $treport)) { if (Test-Path $f) { Remove-Item $f -Force } }
        $p = Start-Probe "--report `"$report`" --term $Shell --term-on-message --term-report `"$treport`""
        try {
            $j = Wait-Json $p $report 10000
            if ($j.error) { throw "probe error: $($j.error)" }
            Start-Sleep -Seconds $SettleSeconds
            $before = Measure-Idle $p $IdleSeconds
            [void][P0.User32]::PostMessageW([IntPtr][int64]$j.hwnd, $WM_APP_TERM_START, [IntPtr]::Zero, [IntPtr]::Zero)
            # wait until the prompt (a line ending with '>') is on the screen
            $t = Wait-Json $p $treport 15000 { param($x) $x.error -or @($x.screen | Where-Object { $_ -match '>\s*$' }).Count -gt 0 }
            if ($t.error) { throw "terminal error: $($t.error)" }
            Start-Sleep -Seconds $SettleSeconds
            $after = Measure-Idle $p $IdleSeconds
            $t = Get-Content $treport -Raw -Encoding UTF8 | ConvertFrom-Json
            $inc = $after.pws_max_bytes - $before.pws_max_bytes
            $incs += $inc
            Write-Record @{ kind = 'term'; run = $i; shell = $Shell; report = $j; term = $t; before = $before; after = $after; increase_bytes = $inc }
            Write-Summary ('{0,3} {1,8:N2}MB {2,8:N2}MB {3,8:N2}MB {4,8:N2}MB {5,8:N3}% {6,8:N3}% {7,6:N0}ms {8,8}  {9}' -f $i,
                ($before.pws_max_bytes / $mb), ($after.pws_max_bytes / $mb), ($inc / $mb), ($after.children_pws_max_bytes / $mb),
                $before.cpu_pct, $after.cpu_pct, $t.ms_first_paint, $after.threads, (Format-Verdict ($inc -le 10000000)))
            if ($i -eq 0) {
                Write-Summary ('    children: {0}; grid {1}x{2}; screen: {3}' -f ($after.children -join ', '), $t.cols, $t.rows, (@($t.screen) -join ' | '))
            }
        }
        finally { Stop-Probe $p }
    }
    Write-Summary ('  median increase {0:N2} MB (NFR-008 <= 10 MB: {1}). children = conhost + shell PWS (recorded only)' -f ((Get-Median ([double[]]$incs)) / $mb), (Format-Verdict ((Get-Median ([double[]]$incs)) -le 10000000)))
    Write-Summary '  prompt = ms from the terminal start to the first painted output'
    Write-Summary ''
}
}
finally {
    [IO.File]::WriteAllLines($summaryPath, $summary, $utf8)
    Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
}
Write-Host ''
Write-Host "records : $jsonl"
Write-Host "summary : $summaryPath"
