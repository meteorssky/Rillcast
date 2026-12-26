[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateRange(1, 2147483647)][int]$RootProcessId,
    [ValidateRange(1, 5)][int]$IntervalSeconds = 1,
    [ValidateRange(2, 10)][int]$Samples = 2
)
$ErrorActionPreference = 'Stop'
$root = Get-Process -Id $RootProcessId -ErrorAction Stop
$rootStarted = $root.StartTime.ToUniversalTime().Ticks
$records = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId)
$ids = [Collections.Generic.HashSet[int]]::new()
[void]$ids.Add($RootProcessId)
do {
    $added = $false
    foreach ($record in $records) {
        if ($ids.Contains([int]$record.ParentProcessId) -and $ids.Add([int]$record.ProcessId)) { $added = $true }
    }
} while ($added)
$identities = @{}
foreach ($processIdItem in $ids) {
    try {
        $item = Get-Process -Id $processIdItem -ErrorAction Stop
        $identities[$processIdItem] = $item.StartTime.ToUniversalTime().Ticks
    } catch {
        if ($processIdItem -eq $RootProcessId) { throw 'Root process exited or became inaccessible.' }
    }
}
if (-not $identities.ContainsKey($RootProcessId) -or $identities[$RootProcessId] -ne $rootStarted) {
    throw 'Root process identity changed.'
}
# Counters are unavailable on some systems; fail rather than treating that as zero.
$sets = @(Get-Counter '\GPU Engine(*)\Utilization Percentage' -SampleInterval $IntervalSeconds -MaxSamples $Samples -ErrorAction Stop)
if ($sets.Count -ne $Samples) { throw 'GPU counter sample count is incomplete.' }
$currentRoot = Get-Process -Id $RootProcessId -ErrorAction Stop
if ($currentRoot.StartTime.ToUniversalTime().Ticks -ne $rootStarted) { throw 'Root process identity changed.' }
$liveIds = [Collections.Generic.HashSet[int]]::new()
foreach ($key in $identities.Keys) {
    try {
        $item = Get-Process -Id $key -ErrorAction Stop
        if ($item.StartTime.ToUniversalTime().Ticks -eq $identities[$key]) { [void]$liveIds.Add([int]$key) }
    } catch { }
}
$result = foreach ($set in $sets) {
    $totals = @{}
    $matched = 0
    foreach ($counter in $set.CounterSamples) {
        if ($counter.InstanceName -match '^pid_(\d+)_luid_.*_engtype_(.+)$' -and $liveIds.Contains([int]$Matches[1])) {
            $value = [double]$counter.CookedValue
            if ([double]::IsNaN($value) -or [double]::IsInfinity($value) -or $value -lt 0) { continue }
            $kind = $Matches[2]
            if (-not $totals.ContainsKey($kind)) { $totals[$kind] = 0.0 }
            $totals[$kind] += $value
            $matched++
        }
    }
    [pscustomobject]@{ matched_counter_instances = $matched; engine_totals_percent = $totals }
}
[pscustomobject]@{
    observed_processes = $identities.Count
    retained_processes = $liveIds.Count
    interval_seconds = $IntervalSeconds
    samples = @($result)
    note = 'Only descendants present at both ends of collection are included. Zero matching counters is unknown, not zero GPU use. Totals by engine type can exceed 100 percent; shared, reparented and short-lived processes may be omitted.'
} | ConvertTo-Json -Depth 5
