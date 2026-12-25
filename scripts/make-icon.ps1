# Draws the program's icon, assets\rustmedia.ico: a white play triangle on a rust-coloured tile. Only needed to change it.
param([string]$Preview) # also saves every size side by side, as a PNG
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$out = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\assets\rustmedia.ico'))

function New-Drawing([int]$size) {
    $picture = New-Object Drawing.Bitmap $size, $size, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($picture)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    # (small ones use the whole square: there are too few pixels for a margin)
    $margin = if ($size -lt 40) { 0 } else { $size * 0.04 }
    $side = $size - 2 * $margin
    $round = $side * 0.44
    $tile = New-Object Drawing.Drawing2D.GraphicsPath
    $tile.AddArc($margin, $margin, $round, $round, 180, 90)
    $tile.AddArc($margin + $side - $round, $margin, $round, $round, 270, 90)
    $tile.AddArc($margin + $side - $round, $margin + $side - $round, $round, $round, 0, 90)
    $tile.AddArc($margin, $margin + $side - $round, $round, $round, 90, 90)
    $tile.CloseFigure()
    $top = New-Object Drawing.PointF 0, 0
    $bottom = New-Object Drawing.PointF 0, $size
    $rust = New-Object Drawing.Drawing2D.LinearGradientBrush $top, $bottom, ([Drawing.Color]::FromArgb(240, 124, 60)), ([Drawing.Color]::FromArgb(178, 62, 24))
    $g.FillPath($rust, $tile)
    # The triangle's middle of mass is in the middle of the tile. A thick outline makes its corners round.
    $points = foreach ($p in @(0.385, 0.29), @(0.385, 0.71), @(0.745, 0.5)) { New-Object Drawing.PointF ($size * $p[0]), ($size * $p[1]) }
    $pen = New-Object Drawing.Pen ([Drawing.Color]::White), ($size * 0.07)
    $pen.LineJoin = 'Round'
    $g.FillPolygon([Drawing.Brushes]::White, [Drawing.PointF[]]$points)
    $g.DrawPolygon($pen, [Drawing.PointF[]]$points)
    $g.Dispose()
    $picture
}

# One size as it is stored in an .ico: the largest as a PNG, the others as plain pixels, which every reader understands.
function Get-Entry($picture) {
    $memory = New-Object IO.MemoryStream
    if ($picture.Width -ge 256) { $picture.Save($memory, [Drawing.Imaging.ImageFormat]::Png); return , $memory.ToArray() }
    $size = $picture.Width
    $w = New-Object IO.BinaryWriter $memory
    # BITMAPINFOHEADER. Its height counts the pixels and the mask below them
    $w.Write([int]40); $w.Write([int]$size); $w.Write([int]($size * 2)); $w.Write([int16]1); $w.Write([int16]32)
    foreach ($i in 1..6) { $w.Write([int]0) }
    for ($y = $size - 1; $y -ge 0; $y--) { for ($x = 0; $x -lt $size; $x++) { $w.Write($picture.GetPixel($x, $y).ToArgb()) } }
    # (an empty mask, one bit for each pixel, in rows of whole 32 bits: the pixels say themselves how much shows)
    $w.Write((New-Object byte[] ([Math]::Ceiling($size / 32) * 4 * $size)))
    , $memory.ToArray()
}

$pictures = foreach ($size in 16, 20, 24, 32, 40, 48, 64, 128, 256) { New-Drawing $size }
$entries = foreach ($picture in $pictures) { , (Get-Entry $picture) }
New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
$file = New-Object IO.BinaryWriter ([IO.File]::Create($out))
$file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]$pictures.Count)
$at = 6 + 16 * $pictures.Count
for ($i = 0; $i -lt $pictures.Count; $i++) {
    $side = [byte]($pictures[$i].Width % 256) # (0 stands for 256)
    $file.Write($side); $file.Write($side); $file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]32)
    $file.Write([int]$entries[$i].Length); $file.Write([int]$at)
    $at += $entries[$i].Length
}
foreach ($entry in $entries) { $file.Write([byte[]]$entry) }
$file.Close()

if ($Preview) {
    $sheet = New-Object Drawing.Bitmap 720, 290
    $g = [Drawing.Graphics]::FromImage($sheet)
    $g.Clear([Drawing.Color]::White)
    $g.FillRectangle([Drawing.Brushes]::Black, 0, 145, 720, 145)
    $x = 10
    foreach ($picture in $pictures) {
        if ($picture.Width -le 128) { $g.DrawImageUnscaled($picture, $x, 8); $g.DrawImageUnscaled($picture, $x, 153); $x += $picture.Width + 12 }
    }
    $g.DrawImageUnscaled($pictures[-1], 450, 17)
    $sheet.Save($Preview, [Drawing.Imaging.ImageFormat]::Png)
}
"Wrote $out ($((Get-Item $out).Length) bytes)"
