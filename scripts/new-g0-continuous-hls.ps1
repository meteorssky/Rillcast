[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$SourcePath,
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [ValidateSet(30, 60)][int]$FrameRate = 60
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $SourcePath -PathType Leaf)) { throw 'Source file does not exist.' }
if (Test-Path -LiteralPath $OutputDirectory) { throw 'Output directory already exists.' }
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) { throw 'ffmpeg is required on PATH.' }
New-Item -ItemType Directory -Path $OutputDirectory -ErrorAction Stop | Out-Null
$playlist = (Join-Path $OutputDirectory 'index.m3u8').Replace('\', '/')
$segment = (Join-Path $OutputDirectory 'segment%03d.m4s').Replace('\', '/')
$keyframeInterval = $FrameRate * 2
& ffmpeg -hide_banner -loglevel error -n -stream_loop 5 -i $SourcePath -t 60 -map 0:v:0 -map 0:a:0 `
    -vf "fps=$FrameRate" -c:v libx264 -pix_fmt yuv420p -preset ultrafast -crf 18 -g $keyframeInterval -keyint_min $keyframeInterval -sc_threshold 0 `
    -c:a aac -b:a 192k -hls_time 2 -hls_playlist_type vod -hls_segment_type fmp4 `
    -hls_fmp4_init_filename init.mp4 -hls_segment_filename $segment -f hls $playlist
if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed with exit code $LASTEXITCODE; inspect partial output." }
Write-Output 'Created continuous-timestamp local HLS source.'
