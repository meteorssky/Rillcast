[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$OutputPath,
    [switch]$Heartbeat,
    [ValidateRange(1, 4)][int]$FlashFrames = 1
)

$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $OutputPath) {
    throw "Output already exists: $OutputPath"
}
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    throw 'ffmpeg is required on PATH.'
}
# 60 fps: configurable white-frame duration starting at 2, 4, 6, 8, and 10 seconds.
$background = if ($Heartbeat) {
    @(
        ",drawbox=x=0:y=0:w=iw:h=ih:color=0x080808:t=fill:enable='eq(mod(n,5),1)'",
        ",drawbox=x=0:y=0:w=iw:h=ih:color=0x101010:t=fill:enable='eq(mod(n,5),2)'",
        ",drawbox=x=0:y=0:w=iw:h=ih:color=0x181818:t=fill:enable='eq(mod(n,5),3)'",
        ",drawbox=x=0:y=0:w=iw:h=ih:color=0x202020:t=fill:enable='eq(mod(n,5),4)'"
    ) -join ''
} else { "" }
$video = "color=c=black:s=640x360:r=60:d=12${background},drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:enable='lt(mod(n,120),$FlashFrames)*gte(n,120)'"
# 48 kHz PCM: a 1 kHz tone starts at the same instants for 50 ms.
$audio = "aevalsrc=exprs='if(lt(mod(t,2),0.05)*gte(t,2),0.5*sin(2*PI*1000*t),0)':s=48000:d=12"
& ffmpeg -hide_banner -loglevel error -n -f lavfi -i $video -f lavfi -i $audio `
    -map 0:v:0 -map 1:a:0 -c:v ffv1 -c:a pcm_s16le -t 12 -f matroska $OutputPath
if ($LASTEXITCODE -ne 0) {
    throw "ffmpeg failed with exit code $LASTEXITCODE. Inspect any partial output before retrying."
}
Write-Output "Created lossless calibration source: $OutputPath"
