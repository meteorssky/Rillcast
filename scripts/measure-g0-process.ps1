[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateRange(1, 2147483647)][int]$RootProcessId,
    [ValidateRange(2, 120)][int]$Seconds = 15,
    [ValidateRange(250, 5000)][int]$IntervalMs = 1000
)
$ErrorActionPreference = 'Stop'
$rootProcess = Get-Process -Id $RootProcessId -ErrorAction Stop
$rootStarted = $rootProcess.StartTime.ToUniversalTime().Ticks
$timer = [Diagnostics.Stopwatch]::StartNew()
$previous = @{}
$samples = [Collections.Generic.List[object]]::new()
$lastAt = $null

while ($timer.Elapsed.TotalSeconds -lt $Seconds) {
    $records = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId)
    $ids = [Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($RootProcessId)
    do {
        $added = $false
        foreach ($record in $records) {
            if ($ids.Contains([int]$record.ParentProcessId) -and $ids.Add([int]$record.ProcessId)) { $added = $true }
        }
    } while ($added)
    $observed = @{}
    $memory = 0L
    $missing = 0
    foreach ($processIdItem in $ids) {
        try {
            $item = Get-Process -Id $processIdItem -ErrorAction Stop
            $start = $item.StartTime.ToUniversalTime().Ticks
            if ($processIdItem -eq $RootProcessId -and $start -ne $rootStarted) { throw 'Root process identity changed.' }
            if ($null -eq $item.CPU) { throw 'Process CPU counter unavailable.' }
            $observed[$processIdItem] = @{ Start = $start; Cpu = [double]$item.CPU }
            $memory += [long]$item.WorkingSet64
        } catch {
            if ($processIdItem -eq $RootProcessId) { throw 'Root process exited or became inaccessible.' }
            $missing++
        }
    }
    $at = $timer.Elapsed.TotalSeconds
    $cpuDelta = 0.0
    $matched = 0
    foreach ($key in $observed.Keys) {
        if ($previous.ContainsKey($key) -and $previous[$key].Start -eq $observed[$key].Start) {
            $delta = $observed[$key].Cpu - $previous[$key].Cpu
            if ($delta -ge 0) { $cpuDelta += $delta; $matched++ }
        }
    }
    $cpuPercent = $null
    if ($null -ne $lastAt -and $at -gt $lastAt -and $matched -gt 0) {
        $cpuPercent = 100.0 * $cpuDelta / ($at - $lastAt)
    }
    $samples.Add([pscustomobject]@{
        elapsed_seconds = [math]::Round($at, 3)
        observed_processes = $observed.Count
        inaccessible_or_exited = $missing
        matched_processes = $matched
        working_set_bytes = $memory
        cpu_percent_one_core = if ($null -eq $cpuPercent) { $null } else { [math]::Round($cpuPercent, 2) }
    })
    $previous = $observed
    $lastAt = $at
    Start-Sleep -Milliseconds $IntervalMs
}
if ($samples.Count -lt 2) { throw 'Insufficient samples.' }
[pscustomobject]@{
    samples = @($samples.ToArray())
    note = 'Only accessible current descendants are counted; CPU uses processes seen in both samples and 100 percent means one logical CPU. Shared, short-lived, reparented and GPU processes may be omitted. Working sets may share memory.'
} | ConvertTo-Json -Depth 5
