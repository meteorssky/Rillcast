[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$ReplayDirectory)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath (Join-Path $ReplayDirectory 'index.m3u8') -PathType Leaf)) { throw 'Replay directory must contain index.m3u8.' }
$experiment = Join-Path $PSScriptRoot '..\experiments\webview'
foreach ($name in @('g0-player.html', 'g0-player.js', 'g0-rebuild.html', 'g0-rebuild.js', 'hls.min.js')) {
    if (Test-Path -LiteralPath (Join-Path $ReplayDirectory $name)) { throw "Destination already exists: $name" }
}
& npm.cmd ci --ignore-scripts --prefix $experiment
if ($LASTEXITCODE -ne 0) { throw "npm ci failed with exit code $LASTEXITCODE" }
Copy-Item -LiteralPath (Join-Path $experiment 'g0-player.html') -Destination $ReplayDirectory
Copy-Item -LiteralPath (Join-Path $experiment 'g0-player.js') -Destination $ReplayDirectory
Copy-Item -LiteralPath (Join-Path $experiment 'g0-rebuild.html') -Destination $ReplayDirectory
Copy-Item -LiteralPath (Join-Path $experiment 'g0-rebuild.js') -Destination $ReplayDirectory
Copy-Item -LiteralPath (Join-Path $experiment 'node_modules\hls.js\dist\hls.min.js') -Destination $ReplayDirectory
Write-Output 'G0 player assets installed into replay directory.'
