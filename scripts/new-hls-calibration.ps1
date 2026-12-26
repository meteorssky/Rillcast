[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$SourcePath,
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [ValidateSet("H264", "HEVC")][string]$Codec = "H264",
    [ValidateSet(30, 60)][int]$FrameRate = 60,
    [ValidateRange(0, 3840)][int]$Width = 0,
    [ValidateRange(0, 2160)][int]$Height = 0
)
$ErrorActionPreference = 'Stop'
if (($Width -eq 0) -xor ($Height -eq 0)) { throw 'Specify both -Width and -Height, or omit both.' }
if (($Width -gt 0 -and $Width -lt 16) -or ($Height -gt 0 -and $Height -lt 16)) { throw 'Width and Height must be at least 16.' }
if (($Width % 2 -ne 0) -or ($Height % 2 -ne 0)) { throw 'Width and Height must be even.' }
if (-not (Test-Path -LiteralPath $SourcePath -PathType Leaf)) { throw 'Source file does not exist.' }
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Output directory already exists; choose a new directory.' }
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) { throw 'ffmpeg is required on PATH.' }
New-Item -ItemType Directory -Path $OutputDirectory -ErrorAction Stop | Out-Null
$playlist = (Join-Path $OutputDirectory 'index.m3u8').Replace('\', '/')
$segment = (Join-Path $OutputDirectory 'segment%03d.m4s').Replace('\', '/')
$keyframeInterval = $FrameRate * 2
$filters = @("fps=$FrameRate")
if ($Width -gt 0) {
    $filters += "scale=${Width}:${Height}:flags=neighbor"
}
$vfArgs = @('-vf', ($filters -join ','))
$videoArgs = if ($Codec -eq 'HEVC') {
    @('-c:v', 'libx265', '-tag:v', 'hvc1', '-x265-params', 'pools=1:frame-threads=1:log-level=error')
} else {
    @('-c:v', 'libx264')
}
& ffmpeg -hide_banner -loglevel error -n -i $SourcePath -map 0:v:0 -map 0:a:0 `
    @vfArgs @videoArgs -pix_fmt yuv420p -preset medium -crf 18 -g $keyframeInterval -keyint_min $keyframeInterval -sc_threshold 0 `
    -c:a aac -b:a 192k -hls_time 2 -hls_playlist_type vod -hls_segment_type fmp4 `
    -hls_fmp4_init_filename init.mp4 -hls_segment_filename $segment -f hls $playlist
if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed with exit code $LASTEXITCODE. Inspect the partial output directory before retrying." }
Write-Output "Created HLS calibration source: $playlist"


