# Makes the small files in tests/media. Needs ffmpeg on the PATH. The results are committed, so the tests do not need it.
$ErrorActionPreference = 'Stop'
# (options with a colon are quoted: PowerShell would split -c:a in two)
$out = Join-Path $PSScriptRoot '..\tests\media'
New-Item -ItemType Directory -Force $out | Out-Null
$ff = @('-y', '-hide_banner', '-loglevel', 'error')
function Invoke-Ffmpeg { & ffmpeg @ff @args; if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed: $args" } }

$picture = 'testsrc2=size=320x180:rate=30:duration=2'
$h264 = @('-c:v', 'libx264', '-preset', 'veryslow', '-crf', '34', '-pix_fmt', 'yuv420p')
Invoke-Ffmpeg -f lavfi -i $picture -f lavfi -i 'sine=440:duration=2' @h264 '-c:a' aac '-b:a' 32k "$out\clip.mp4"
Invoke-Ffmpeg -f lavfi -i $picture -an '-c:v' libvpx-vp9 -crf 50 '-b:v' 0 "$out\silent.webm"

# The same pictures with a note to turn them, as a phone held upright writes.
Invoke-Ffmpeg -display_rotation 90 -i "$out\clip.mp4" -c copy "$out\turned.mp4"

$srt = Join-Path ([IO.Path]::GetTempPath()) 'rustmedia-fixture.srt'
[IO.File]::WriteAllText($srt, "1`n00:00:00,200 --> 00:00:01,800`nHello`n")
Invoke-Ffmpeg -f lavfi -i $picture -f lavfi -i 'sine=440:duration=2' -f lavfi -i 'sine=880:duration=2' -i $srt `
    -map 0 -map 1 -map 2 -map 3 @h264 '-c:a' aac '-b:a' 32k '-c:s' srt `
    '-metadata:s:a:0' title=English '-metadata:s:a:1' title=Commentary '-metadata:s:s:0' title=Subtitles "$out\tracks.mkv"
Remove-Item $srt

# One flat colour, so a test can name the colour it expects in the middle.
$flat = 'color=c=0xC86432:size=64x48:duration=1:rate=1'
Invoke-Ffmpeg -f lavfi -i $flat '-frames:v' 1 -update 1 -pix_fmt yuvj444p '-q:v' 2 "$out\photo.jpg"
foreach ($ext in 'png', 'bmp', 'tiff') { Invoke-Ffmpeg -f lavfi -i $flat '-frames:v' 1 -update 1 -pix_fmt rgb24 "$out\photo.$ext" }
Invoke-Ffmpeg -f lavfi -i $flat '-frames:v' 1 -update 1 '-c:v' libwebp -lossless 1 "$out\photo.webp"
Invoke-Ffmpeg -f lavfi -i $flat '-frames:v' 1 '-c:v' libaom-av1 -still-picture 1 -pix_fmt yuv444p "$out\photo.avif"
Invoke-Ffmpeg -f lavfi -i 'testsrc=size=64x48:rate=10:duration=0.3' -loop 0 "$out\anim.gif"
Get-ChildItem $out | Select-Object Name, Length
