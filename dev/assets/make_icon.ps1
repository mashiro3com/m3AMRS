param([string]$OutDir)
Add-Type -AssemblyName System.Drawing

function New-IconBitmap([int]$S) {
    $bmp = New-Object System.Drawing.Bitmap $S, $S, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)

    # rounded square, pink -> purple gradient
    $m = [float]($S * 0.04); $w = [float]($S - 2 * $m); $r = [float]($S * 0.22)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $path.AddArc($m, $m, $d, $d, 180, 90)
    $path.AddArc($m + $w - $d, $m, $d, $d, 270, 90)
    $path.AddArc($m + $w - $d, $m + $w - $d, $d, $d, 0, 90)
    $path.AddArc($m, $m + $w - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $rect = New-Object System.Drawing.RectangleF 0, 0, $S, $S
    $c1 = [System.Drawing.Color]::FromArgb(255, 0xF0, 0x6B, 0xB8)
    $c2 = [System.Drawing.Color]::FromArgb(255, 0xB5, 0x7A, 0xEE)
    $br = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect, $c1, $c2, 45.0
    $g.FillPath($br, $path)

    # soft highlight on the upper half
    $rect2 = New-Object System.Drawing.RectangleF 0, 0, $S, ([float]($S * 0.55))
    $hl = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect2, ([System.Drawing.Color]::FromArgb(70, 255, 255, 255)), ([System.Drawing.Color]::FromArgb(0, 255, 255, 255)), 90.0
    $g.SetClip($path)
    $g.FillRectangle($hl, 0, 0, $S, [int]($S * 0.55))
    $g.ResetClip()

    # waveform bars
    $heights = @(0.22, 0.42, 0.68, 0.46, 0.84, 0.40, 0.26)
    $n = $heights.Count
    $areaW = $S * 0.62; $x0 = ($S - $areaW) / 2
    $barW = $areaW / ($n * 1.7 - 0.7); $gap = $barW * 0.7
    $white = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(245, 255, 255, 255))
    for ($i = 0; $i -lt $n; $i++) {
        $bh = [float]($S * 0.5 * $heights[$i]); $bx = [float]($x0 + $i * ($barW + $gap)); $by = [float](($S - $bh) / 2 + $S * 0.03)
        $bp = New-Object System.Drawing.Drawing2D.GraphicsPath
        $rr = [float]($barW)
        $bp.AddArc($bx, $by, $rr, $rr, 180, 180)
        $bp.AddArc($bx, $by + $bh - $rr, $rr, $rr, 0, 180)
        $bp.CloseFigure()
        $g.FillPath($white, $bp)
    }

    # sparkle (4-point star) top right
    if ($S -ge 32) {
        $cx = [float]($S * 0.76); $cy = [float]($S * 0.27); $o = [float]($S * 0.10); $in = [float]($S * 0.028)
        $pts = @(
            (New-Object System.Drawing.PointF $cx, ($cy - $o)), (New-Object System.Drawing.PointF ($cx + $in), ($cy - $in)),
            (New-Object System.Drawing.PointF ($cx + $o), $cy), (New-Object System.Drawing.PointF ($cx + $in), ($cy + $in)),
            (New-Object System.Drawing.PointF $cx, ($cy + $o)), (New-Object System.Drawing.PointF ($cx - $in), ($cy + $in)),
            (New-Object System.Drawing.PointF ($cx - $o), $cy), (New-Object System.Drawing.PointF ($cx - $in), ($cy - $in))
        )
        $g.FillPolygon((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::White)), [System.Drawing.PointF[]]$pts)
    }
    $g.Dispose()
    return $bmp
}

function Get-PngBytes($bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    return , $ms.ToArray()
}

$sizes = @(256, 128, 64, 48, 32, 24, 16)
$pngs = @{}
foreach ($s in $sizes) {
    # draw large then downscale for crisp small sizes
    $big = New-IconBitmap 512
    $small = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($small)
    $g.InterpolationMode = 'HighQualityBicubic'; $g.SmoothingMode = 'HighQuality'; $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.DrawImage($big, 0, 0, $s, $s)
    $g.Dispose(); $big.Dispose()
    $pngs[$s] = Get-PngBytes $small
    if ($s -eq 128) { [System.IO.File]::WriteAllBytes((Join-Path $OutDir 'icon.png'), $pngs[$s]) }
    $small.Dispose()
}

# ICO with PNG-compressed entries
$ms = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter $ms
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
foreach ($s in $sizes) {
    $len = $pngs[$s].Length
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]$len); $bw.Write([uint32]$offset)
    $offset += $len
}
foreach ($s in $sizes) { $bw.Write($pngs[$s]) }
$bw.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $OutDir 'icon.ico'), $ms.ToArray())
[System.IO.File]::WriteAllBytes((Join-Path $OutDir 'icon_preview_256.png'), $pngs[256])
"done"
