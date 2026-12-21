Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$src = [System.Drawing.Bitmap]::FromFile((Join-Path $root 'pshop_icon_raw.png'))
$w = $src.Width; $h = $src.Height

# 1) 找 alpha 包围盒
$minX = $w; $minY = $h; $maxX = 0; $maxY = 0
$rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
$data = $src.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$bytes = New-Object byte[] ($data.Stride * $h)
[System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
$src.UnlockBits($data)
for ($y = 0; $y -lt $h; $y++) {
  $row = $y * $data.Stride
  for ($x = 0; $x -lt $w; $x++) {
    $a = $bytes[$row + $x * 4 + 3]
    if ($a -gt 24) {
      if ($x -lt $minX) { $minX = $x }
      if ($x -gt $maxX) { $maxX = $x }
      if ($y -lt $minY) { $minY = $y }
      if ($y -gt $maxY) { $maxY = $y }
    }
  }
}
$bw = $maxX - $minX + 1; $bh = $maxY - $minY + 1
$side = [Math]::Max($bw, $bh)
$pad = [int]($side * 0.03)
$cropSide = $side + $pad * 2
$cx = [int](($minX + $maxX) / 2); $cy = [int](($minY + $maxY) / 2)
$cropX = $cx - [int]($cropSide / 2); $cropY = $cy - [int]($cropSide / 2)
Write-Host "bbox=($minX,$minY)-($maxX,$maxY) side=$side crop=$cropSide @($cropX,$cropY)"

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128)
$entries = @()

function Render-Size([int]$s) {
  $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.Clear([System.Drawing.Color]::Transparent)
  $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceOver
  $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
  $dest = New-Object System.Drawing.Rectangle 0, 0, $s, $s
  $sr = New-Object System.Drawing.Rectangle $cropX, $cropY, $cropSide, $cropSide
  $g.DrawImage($src, $dest, $sr, [System.Drawing.GraphicsUnit]::Pixel)
  $g.Dispose()
  return $bmp
}

foreach ($s in $sizes) {
  $bmp = Render-Size $s
  # 取 BGRA（自上而下）
  $r = New-Object System.Drawing.Rectangle 0, 0, $s, $s
  $d = $bmp.LockBits($r, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $px = New-Object byte[] ($d.Stride * $s)
  [System.Runtime.InteropServices.Marshal]::Copy($d.Scan0, $px, 0, $px.Length)
  $bmp.UnlockBits($d)
  $bmp.Dispose()
  $maskStride = [int]([Math]::Ceiling($s / 8.0 / 4.0) * 4)
  $ms = New-Object System.IO.MemoryStream
  $bwri = New-Object System.IO.BinaryWriter $ms
  # BITMAPINFOHEADER
  $bwri.Write([uint32]40); $bwri.Write([int32]$s); $bwri.Write([int32]($s * 2))
  $bwri.Write([uint16]1); $bwri.Write([uint16]32); $bwri.Write([uint32]0)
  $bwri.Write([uint32]($s * $s * 4 + $maskStride * $s)); $bwri.Write([int32]0); $bwri.Write([int32]0)
  $bwri.Write([uint32]0); $bwri.Write([uint32]0)
  # XOR 位图（自下而上）
  for ($y = $s - 1; $y -ge 0; $y--) {
    $bwri.Write($px, $y * $d.Stride, $s * 4)
  }
  # AND mask（自下而上，alpha==0 置 1）
  for ($y = $s - 1; $y -ge 0; $y--) {
    $rowBytes = New-Object byte[] $maskStride
    for ($x = 0; $x -lt $s; $x++) {
      $a = $px[$y * $d.Stride + $x * 4 + 3]
      if ($a -eq 0) { $rowBytes[[int][Math]::Floor($x / 8)] = $rowBytes[[int][Math]::Floor($x / 8)] -bor (1 -shl (7 - ($x % 8))) }
    }
    $bwri.Write($rowBytes, 0, $maskStride)
  }
  $bwri.Flush()
  $entries += , @($s, $ms.ToArray())
  # 同时导出 256 PNG 预览
  if ($s -eq 256) {
    $b2 = Render-Size 256
    $b2.Save((Join-Path $root 'pshop_icon_256.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    $b2.Dispose()
  }
}
$src.Dispose()

$out = New-Object System.IO.MemoryStream
$w2 = New-Object System.IO.BinaryWriter $out
$w2.Write([uint16]0); $w2.Write([uint16]1); $w2.Write([uint16]$entries.Count)
$offset = 6 + 16 * $entries.Count
foreach ($e in $entries) {
  $s = $e[0]; $len = $e[1].Length
  $wb = if ($s -ge 256) { 0 } else { $s }
  $w2.Write([byte]$wb); $w2.Write([byte]$wb); $w2.Write([byte]0); $w2.Write([byte]0)
  $w2.Write([uint16]1); $w2.Write([uint16]32)
  $w2.Write([uint32]$len); $w2.Write([uint32]$offset)
  $offset += $len
}
foreach ($e in $entries) { $w2.Write($e[1], 0, $e[1].Length) }
$w2.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $root 'pshop.ico'), $out.ToArray())
Write-Host "ico written: $((Get-Item (Join-Path $root 'pshop.ico')).Length) bytes"