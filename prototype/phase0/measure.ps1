# Phase 0 measurement harness for phase0-probe.exe
# NOTE: keep this file ASCII-only. Windows PowerShell 5.1 reads BOM-less scripts as ANSI (Shift-JIS).
#
# Criteria (docs/01_Project_Design/01_Requirements.md):
#   NFR-001 startup   : median <= 100 ms (cold start). Warm start is recorded only.
#   NFR-002 memory    : max private working set during 60 s idle, starting 10 s after first paint <= 30 MB
#   NFR-003 exe size  : <= 10,000,000 bytes
#   NFR-004 idle CPU  : average over the same 60 s <= 0.1 % of all logical CPUs
#   ASM-069 GPU memory: recorded as a breakdown. On integrated GPUs it is already inside the private
#                       working set, so NFR-002 is judged on PWS including it (PO decision 2026-11-27)

[CmdletBinding()]
param(
    [int]$Runs = 20,
    [int]$SettleSeconds = 10,
    [int]$IdleSeconds = 60,
    [string[]]$Renders = @('dwrite-gdi', 'd2d-sw', 'gdi'),
    # empty | code | mixed | jp | emoji
    [string[]]$Contents = @('empty', 'mixed'),
    # startup only: '--show' values, e.g. normal, prerender, prerender+lateactivate (idle always uses normal)
    [string[]]$Shows = @('normal'),
    # record the messages handled inside ShowWindow (written to the .jsonl)
    [switch]$Trace,
    # extra probe arguments appended as-is, e.g. '--surface 3840x2160 --band 128' (recorded in the .jsonl)
    [string]$ExtraArgs = '',
    # Path to Sysinternals RAMMap64.exe. When given, the standby list is emptied before every
    # startup run to approximate a cold start (requires an elevated shell).
    [string]$RamMap = '',
    [switch]$SkipBuild,
    [switch]$SkipStartup,
    [switch]$SkipIdle
)

$ErrorActionPreference = 'Stop'
# 'powershell -File' passes "a,b" as one string; split it here so both call styles work
$Renders = @($Renders | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Contents = @($Contents | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Shows = @($Shows | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$root = $PSScriptRoot
$exe = Join-Path $root 'target\release\phase0-probe.exe'
$resultsDir = Join-Path $root 'results'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$jsonl = Join-Path $resultsDir "phase0-$stamp.jsonl"
$summaryPath = Join-Path $resultsDir "phase0-$stamp.txt"
$tmpDir = Join-Path ([IO.Path]::GetTempPath()) "phase0-probe-$PID"
$utf8 = New-Object System.Text.UTF8Encoding($false)
$summary = New-Object System.Collections.Generic.List[string]

New-Item -ItemType Directory -Force -Path $resultsDir | Out-Null
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

function Write-Record($obj) {
    [IO.File]::AppendAllText($jsonl, ($obj | ConvertTo-Json -Compress -Depth 5) + "`n", $utf8)
}

function Write-Summary([string]$line) {
    Write-Host $line
    $summary.Add($line)
}

function Get-Median([double[]]$xs) {
    $s = @($xs | Sort-Object)
    $n = $s.Count
    if ($n -eq 0) { return [double]::NaN }
    if ($n % 2 -eq 1) { return $s[($n - 1) / 2] }
    return ($s[$n / 2 - 1] + $s[$n / 2]) / 2
}

function Get-Percentile([double[]]$xs, [double]$p) {
    # nearest-rank
    $s = @($xs | Sort-Object)
    if ($s.Count -eq 0) { return [double]::NaN }
    $k = [Math]::Ceiling($p / 100.0 * $s.Count) - 1
    if ($k -lt 0) { $k = 0 }
    return $s[$k]
}

function Format-Verdict([bool]$ok) { if ($ok) { 'PASS' } else { 'FAIL' } }

function Start-Probe([string]$render, [string]$content, [string]$report, [switch]$ExitAfterPaint, [string]$show = 'normal') {
    if (Test-Path $report) { Remove-Item $report -Force }
    $a = "--render $render --content $content --show $show --report `"$report`""
    if ($Trace) { $a += ' --trace' }
    if ($ExtraArgs) { $a += ' ' + $ExtraArgs }
    if ($ExitAfterPaint) { $a += ' --exit-after-paint' }
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = $a
    $psi.UseShellExecute = $false
    return [System.Diagnostics.Process]::Start($psi)
}

function Read-Report([System.Diagnostics.Process]$proc, [string]$report) {
    if (-not (Test-Path $report)) { throw "probe exited with code $($proc.ExitCode) without writing a report: $report" }
    return (Get-Content $report -Raw | ConvertFrom-Json)
}

function Wait-Report([System.Diagnostics.Process]$proc, [string]$report, [int]$timeoutMs) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        if (Test-Path $report) { return (Get-Content $report -Raw | ConvertFrom-Json) }
        if ($proc.HasExited) { return (Read-Report $proc $report) }
        Start-Sleep -Milliseconds 20
    }
    throw "report not written within $timeoutMs ms: $report"
}

function Get-PrivateWorkingSet([int]$procId) {
    # WMI class names are not localized (Get-Counter paths are, on Japanese Windows)
    $p = Get-CimInstance -ClassName Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$procId"
    if ($null -eq $p) { return -1 }
    return [int64]$p.WorkingSetPrivate
}

function Get-GpuMemory([int]$procId) {
    $rows = @(Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like "pid_$($procId)_*" })
    $ded = ($rows | Measure-Object -Property DedicatedUsage -Sum).Sum
    $sha = ($rows | Measure-Object -Property SharedUsage -Sum).Sum
    if ($null -eq $ded) { $ded = 0 }
    if ($null -eq $sha) { $sha = 0 }
    return @{ dedicated = [int64]$ded; shared = [int64]$sha }
}

# ---------------------------------------------------------------- build
if (-not $SkipBuild) {
    Write-Host '== cargo build --release'
    # cargo prints progress on stderr; PS 5.1 may turn that into errors under 'Stop'
    $ErrorActionPreference = 'Continue'
    & cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
    $buildExit = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($buildExit -ne 0) { throw "cargo build failed ($buildExit)" }
}
if (-not (Test-Path $exe)) { throw "exe not found: $exe" }

# ---------------------------------------------------------------- environment
$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object {
        @{ name = $_.Name; driver = $_.DriverVersion; h = $_.CurrentHorizontalResolution; v = $_.CurrentVerticalResolution; hz = $_.CurrentRefreshRate }
    })
$logical = [Environment]::ProcessorCount
$exeSize = (Get-Item $exe).Length
$rustc = if (Get-Command rustc -ErrorAction SilentlyContinue) { (& rustc --version) } else { "unknown (rustc not on PATH)" }

Write-Record @{
    kind = 'env'; time = (Get-Date).ToString('o')
    os = "$($os.Caption) $($os.Version)"; cpu = $cpu.Name; logical_cpus = $logical
    ram_bytes = [int64]$os.TotalVisibleMemorySize * 1024; gpus = $gpus; rustc = $rustc
    exe_bytes = $exeSize
}

Write-Summary "Phase 0 probe measurement  $stamp"
Write-Summary "OS   : $($os.Caption) $($os.Version)"
Write-Summary "CPU  : $($cpu.Name) ($logical logical)"
foreach ($g in $gpus) { Write-Summary "GPU  : $($g.name)  $($g.h)x$($g.v) @$($g.hz)Hz" }
Write-Summary "rustc: $rustc"
if ($ExtraArgs) { Write-Summary "extra: $ExtraArgs" }
Write-Summary ''
Write-Summary ("NFR-003 exe size : {0:N0} bytes  (<= 10,000,000)  {1}" -f $exeSize, (Format-Verdict ($exeSize -le 10000000)))
Write-Summary ''

# ---------------------------------------------------------------- startup
if (-not $SkipStartup) {
    $mode = if ($RamMap) { 'cold (standby list emptied)' } else { 'warm' }
    Write-Summary "== Startup: process creation -> first frame presented ($mode, $Runs runs)"
    $hdr = '{0,-10} {1,-6} {2,-24} {3,7} {4,7} {5,7} | {6,6} {7,6} {8,6} {9,6} {10,6} {11,6}  {12}'
    Write-Summary ($hdr -f 'render', 'content', 'show', 'median', 'p95', 'max', 'main', 'window', 'gfx', 'target', 'rendr', 'shown', 'NFR-001')
    foreach ($r in $Renders) {
        foreach ($c in $Contents) {
          foreach ($s in $Shows) {
            $report = Join-Path $tmpDir "startup-$r-$c.json"
            # one discarded warm-up run (loads the exe and DLLs into the cache in warm mode)
            if (-not $RamMap) {
                $p = Start-Probe $r $c $report -ExitAfterPaint -show $s
                $p.WaitForExit(10000) | Out-Null
            }
            $rows = @()
            for ($i = 0; $i -lt $Runs; $i++) {
                if ($RamMap) {
                    & $RamMap -Et | Out-Null   # -Et = empty standby list (file cache). -Es would empty the system working set only
                    Start-Sleep -Milliseconds 500
                }
                $p = Start-Probe $r $c $report -ExitAfterPaint -show $s
                if (-not $p.WaitForExit(10000)) { $p.Kill(); throw "probe hung ($r/$c/$s)" }
                $j = Read-Report $p $report
                if ($j.error) { throw "probe error ($r/$c/$s): $($j.error)" }
                $rows += $j
                Write-Record @{ kind = 'startup'; mode = $mode; run = $i; render = $r; content = $c; show = $s; report = $j }
            }
            $total = [double[]]($rows | ForEach-Object { $_.ms_first_present })
            $med = Get-Median $total
            $line = '{0,-10} {1,-6} {2,-24} {3,7:N1} {4,7:N1} {5,7:N1} | {6,6:N1} {7,6:N1} {8,6:N1} {9,6:N1} {10,6:N1} {11,6:N1}  {12}' -f $r, $c, $s, $med,
                (Get-Percentile $total 95), ($total | Measure-Object -Maximum).Maximum,
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_main }))),
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_window }))),
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_gfx_init }))),
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_target }))),
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_rendered }))),
                (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_shown }))),
                $(if ($RamMap) { Format-Verdict ($med -le 100) } else { "($(Format-Verdict ($med -le 100)) warm)" })
            if ($s -like '*lateactivate*') {
                $act = @($rows | Where-Object { $_.activated }).Count
                $line += ('  activated {0}/{1}, +{2:N1} ms' -f $act, $rows.Count,
                    (Get-Median ([double[]]($rows | ForEach-Object { $_.ms_activated - $_.ms_first_present }))))
            }
            Write-Summary $line
          }
        }
    }
    Write-Summary '  columns main..shown = median ms from process creation to the end of each step (-1 = not applicable)'
    Write-Summary '  target = render target / bitmap target created, rendr = first frame drawn into the memory DC (dwrite-gdi)'
    Write-Summary ''
}

# ---------------------------------------------------------------- idle
if (-not $SkipIdle) {
    Write-Summary "== Idle: $IdleSeconds s window starting $SettleSeconds s after first paint"
    Write-Summary ('{0,-10} {1,-6} {2,10} {3,10} {4,10} {5,9} {6,8} {7,10} {8,10}  {9}' -f 'render', 'content', 'PWS max', 'commit', 'WS', 'CPU avg', 'threads', 'GPU ded', 'GPU shr', 'NFR-002 / NFR-004')
    foreach ($r in $Renders) {
        foreach ($c in $Contents) {
            $report = Join-Path $tmpDir "idle-$r-$c.json"
            $p = Start-Probe $r $c $report
            try {
                $j = Wait-Report $p $report 10000
                if ($j.error) { throw "probe error ($r/$c): $($j.error)" }
                Start-Sleep -Seconds $SettleSeconds
                $p.Refresh()
                $cpu0 = $p.TotalProcessorTime
                $sw = [Diagnostics.Stopwatch]::StartNew()
                $maxPws = [int64]0
                $samples = @()
                while ($sw.Elapsed.TotalSeconds -lt $IdleSeconds) {
                    $pws = Get-PrivateWorkingSet $p.Id
                    if ($pws -gt $maxPws) { $maxPws = $pws }
                    $samples += $pws
                    Start-Sleep -Milliseconds 1000
                }
                $p.Refresh()
                $cpu1 = $p.TotalProcessorTime
                $elapsedMs = $sw.Elapsed.TotalMilliseconds
                $cpuPct = ($cpu1 - $cpu0).TotalMilliseconds / ($elapsedMs * $logical) * 100.0
                $gpu = Get-GpuMemory $p.Id
                $rec = @{
                    kind = 'idle'; render = $r; content = $c; report = $j
                    pws_max_bytes = $maxPws; pws_samples = $samples
                    commit_bytes = [int64]$p.PrivateMemorySize64; ws_bytes = [int64]$p.WorkingSet64
                    cpu_ms = ($cpu1 - $cpu0).TotalMilliseconds; elapsed_ms = $elapsedMs; cpu_pct = $cpuPct
                    threads = $p.Threads.Count; handles = $p.HandleCount
                    gpu_dedicated_bytes = $gpu.dedicated; gpu_shared_bytes = $gpu.shared
                }
                Write-Record $rec
                $mb = 1000000.0
                Write-Summary ('{0,-10} {1,-6} {2,8:N2}MB {3,8:N2}MB {4,8:N2}MB {5,8:N3}% {6,8} {7,8:N2}MB {8,8:N2}MB  {9} / {10}' -f $r, $c,
                    ($maxPws / $mb), ($p.PrivateMemorySize64 / $mb), ($p.WorkingSet64 / $mb), $cpuPct, $p.Threads.Count,
                    ($gpu.dedicated / $mb), ($gpu.shared / $mb),
                    (Format-Verdict ($maxPws -gt 0 -and $maxPws -le 30000000)), (Format-Verdict ($cpuPct -le 0.1)))
            }
            finally {
                if (-not $p.HasExited) {
                    $p.CloseMainWindow() | Out-Null
                    if (-not $p.WaitForExit(5000)) { $p.Kill() }
                }
            }
        }
    }
    Write-Summary '  PWS = private working set (Task Manager "Memory"), MB = 1,000,000 bytes'
}

[IO.File]::WriteAllLines($summaryPath, $summary, $utf8)
Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
Write-Host ''
Write-Host "records : $jsonl"
Write-Host "summary : $summaryPath"
