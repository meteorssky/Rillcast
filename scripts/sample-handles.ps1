<#
.SYNOPSIS
  Samples handle, thread and TCP connection counts of a running Rillcast process tree
  to spot resource leaks (e.g. after repeatedly switching channels).

.EXAMPLE
  powershell -File scripts\sample-handles.ps1 -RootProcessId 1234 -Minutes 30 -OutCsv output\handles.csv

  Start the app, then run this while switching channels 10-20 times and idling.
  Handles/Threads/TCP that only rise and never fall back indicate a leak.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateRange(1, 2147483647)][int]$RootProcessId,
    [ValidateRange(1, 1440)][int]$Minutes = 10,
    [ValidateRange(5, 600)][int]$IntervalSeconds = 30,
    [string]$OutCsv
)
$ErrorActionPreference = 'Stop'
$root = Get-Process -Id $RootProcessId -ErrorAction Stop
$rootStart = $root.StartTime.Ticks
$rows = [Collections.Generic.List[object]]::new()
$timer = [Diagnostics.Stopwatch]::StartNew()

function Get-Tree([int]$RootId) {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId)
    $ids = [Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($RootId)
    do {
        $added = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId) -and $ids.Add([int]$p.ProcessId)) { $added = $true }
        }
    } while ($added)
    $ids
}

while ($timer.Elapsed.TotalMinutes -lt $Minutes) {
    try {
        $self = Get-Process -Id $RootProcessId -ErrorAction Stop
        if ($self.StartTime.Ticks -ne $rootStart) { throw 'identity changed' }
    } catch {
        Write-Warning 'Root process exited; stopping.'
        break
    }
    $ids = Get-Tree $RootProcessId
    $handles = 0; $threads = 0
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($p) { $handles += $p.HandleCount; $threads += $p.Threads.Count }
    }
    $conns = @(Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $ids.Contains([int]$_.OwningProcess) })
    $rows.Add([pscustomobject]@{
        ElapsedSec  = [int]$timer.Elapsed.TotalSeconds
        RootHandles = $self.HandleCount
        RootThreads = $self.Threads.Count
        TreeHandles = $handles
        TreeThreads = $threads
        TcpEstablished = @($conns | Where-Object State -eq 'Established').Count
        TcpCloseWait   = @($conns | Where-Object State -eq 'CloseWait').Count
        WorkingSetMB   = [int]($self.WorkingSet64 / 1MB)
    })
    $last = $rows[$rows.Count - 1]
    '{0,6}s  handles={1} threads={2} tcp={3} closewait={4} ws={5}MB' -f $last.ElapsedSec, $last.RootHandles, $last.RootThreads, $last.TcpEstablished, $last.TcpCloseWait, $last.WorkingSetMB
    Start-Sleep -Seconds $IntervalSeconds
}

if ($OutCsv) {
    $dir = Split-Path -Parent $OutCsv
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force $dir | Out-Null }
    $rows | Export-Csv -NoTypeInformation -Encoding utf8 -Path $OutCsv
}
if ($rows.Count -ge 2) {
    $first = $rows[0]; $final = $rows[$rows.Count - 1]
    'Summary (first -> last, max):'
    foreach ($col in 'RootHandles', 'RootThreads', 'TcpEstablished', 'TcpCloseWait', 'WorkingSetMB') {
        $max = ($rows | Measure-Object -Property $col -Maximum).Maximum
        '  {0}: {1} -> {2} (max {3})' -f $col, $first.$col, $final.$col, $max
    }
}
