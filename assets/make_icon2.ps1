Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $MyInvocation.MyCommand.Path

function New-RoundedRectPathPoints([double]$L, [double]$T, [double]$R, [double]$B, [double]$rad) {
  return @{ L = $L; T = $T; R = $R; B = $B; Rr = $rad }
}

# 在 1024x1024 逻辑坐标系里画 PShop 图标：
#  1) 粗体圆角 "P"（单笔：竖 + 上碗）
#  2) 从 P 竖的底部出发，逆时针绕一圈的圆角正方形取景框，回到 P 竖两侧留出小口（不封死），两个端头做 45° 斜切成尖角
function Draw-Logo($g, [bool]$color, [double]$strokeK, [double]$sizeForK, [string]$lineHex = "#000000") {
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
  $g.Clear([System.Drawing.Color]::Transparent)

  $sw = 110.0 * $strokeK
  $xs = 384.0            # P 竖的 x
  $yTop = 296.0          # P 顶
  $yBot = 800.0          # P 竖底（也是取景框下边中心线）
  $bowlBot = 562.0       # P 上碗底
  $bx = 508.0            # 上碗直线结束、开始转弯的 x
  $rB = ($bowlBot - $yTop) / 2.0
  $cyB = ($bowlBot + $yTop) / 2.0

  # ---------- P 路径 ----------
  $pPath = New-Object System.Drawing.Drawing2D.GraphicsPath
  $pPath.StartFigure()
  $pPath.AddLine([float]$xs, [float]$yBot, [float]$xs, [float]$yTop)
  $pPath.AddLine([float]$xs, [float]$yTop, [float]$bx, [float]$yTop)
  $pPath.AddArc([float]($bx - $rB), [float]($yTop), [float]($rB * 2), [float]($rB * 2), -90, 180)
  $pPath.AddLine([float]$bx, [float]$bowlBot, [float]$xs, [float]$bowlBot)

  # ---------- 取景框路径（逆时针：下右 -> 右 -> 上 -> 左 -> 下左） ----------
  $L = 132.0; $R = 868.0; $T = 158.0; $B = $yBot; $rad = 132.0
  $gapOut = $sw / 2.0 + 150.0  # 端头（平切处）距 P 竖中心；斜切尖角会再伸回约 0.95*sw，最终留出小口
  $xA = $xs + $gapOut          # 起点（P 竖右侧）
  $xB = $xs - $gapOut          # 终点（P 竖左侧）
  $fPath = New-Object System.Drawing.Drawing2D.GraphicsPath
  $fPath.StartFigure()
  $fPath.AddLine([float]$xA, [float]$B, [float]($R - $rad), [float]$B)
  $fPath.AddArc([float]($R - $rad * 2), [float]($B - $rad * 2), [float]($rad * 2), [float]($rad * 2), 90, -90)
  $fPath.AddLine([float]$R, [float]($B - $rad), [float]$R, [float]($T + $rad))
  $fPath.AddArc([float]($R - $rad * 2), [float]$T, [float]($rad * 2), [float]($rad * 2), 0, -90)
  $fPath.AddLine([float]($R - $rad), [float]$T, [float]($L + $rad), [float]$T)
  $fPath.AddArc([float]$L, [float]$T, [float]($rad * 2), [float]($rad * 2), -90, -90)
  $fPath.AddLine([float]$L, [float]($T + $rad), [float]$L, [float]($B - $rad))
  $fPath.AddArc([float]$L, [float]($B - $rad * 2), [float]($rad * 2), [float]($rad * 2), 180, -90)
  $fPath.AddLine([float]($L + $rad), [float]$B, [float]$xB, [float]$B)

  $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::Black), ([float]$sw)
  $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
  $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
  $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round

  # 取景框用平头笔触，两端另补 45° 斜切三角，形成 PixPin 式的"尖尖"
  $penF = New-Object System.Drawing.Pen ([System.Drawing.Color]::Black), ([float]$sw)
  $penF.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
  $penF.StartCap = [System.Drawing.Drawing2D.LineCap]::Flat
  $penF.EndCap = [System.Drawing.Drawing2D.LineCap]::Flat

  $tip = $sw * 0.96
  $triA = [System.Drawing.PointF[]]@(
    (New-Object System.Drawing.PointF([float]$xA, [float]($B - $sw / 2))),
    (New-Object System.Drawing.PointF([float]$xA, [float]($B + $sw / 2))),
    (New-Object System.Drawing.PointF([float]($xA - $tip), [float]($B + $sw / 2)))
  )
  $triB = [System.Drawing.PointF[]]@(
    (New-Object System.Drawing.PointF([float]$xB, [float]($B - $sw / 2))),
    (New-Object System.Drawing.PointF([float]$xB, [float]($B + $sw / 2))),
    (New-Object System.Drawing.PointF([float]($xB + $tip), [float]($B + $sw / 2)))
  )

  if ($color) {
    # P：蓝色渐变（上亮下深）
    $brP = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.PointF(360, 240)), (New-Object System.Drawing.PointF(520, 860)), ([System.Drawing.ColorTranslator]::FromHtml('#55A8FF')), ([System.Drawing.ColorTranslator]::FromHtml('#1E6BEA'))
    $pen.Brush = $brP
    $g.DrawPath($pen, $pPath)
    # 取景框：浅蓝渐变
    $brF = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.PointF(132, 130)), (New-Object System.Drawing.PointF(868, 860)), ([System.Drawing.ColorTranslator]::FromHtml('#C6DEFF')), ([System.Drawing.ColorTranslator]::FromHtml('#7FB0FF'))
    $penF.Brush = $brF
    $g.DrawPath($penF, $fPath)
    $g.FillPolygon($brF, $triA)
    $g.FillPolygon($brF, $triB)
  } else {
    $lc = [System.Drawing.ColorTranslator]::FromHtml($lineHex)
    $pen.Color = $lc
    $g.DrawPath($pen, $pPath)
    $penF.Color = $lc
    $g.DrawPath($penF, $fPath)
    $blk = New-Object System.Drawing.SolidBrush $lc
    $g.FillPolygon($blk, $triA)
    $g.FillPolygon($blk, $triB)
  }
  $penF.Dispose()
  $pen.Dispose(); $pPath.Dispose(); $fPath.Dispose()
}

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)

function Build-Ico([string]$outIco, [string]$outPng, [bool]$color, [bool]$titlebar, [string]$lineHex = "#000000") {
  $entries = @()
  foreach ($s in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $scale = $s / 1024.0
    $g.ScaleTransform([float]$scale, [float]$scale)
    # 小尺寸适当加粗，保证 16px 标题栏也清晰
    $k = 1.0
    if ($titlebar) {
      if ($s -le 16) { $k = 1.28 } elseif ($s -le 24) { $k = 1.16 } elseif ($s -le 32) { $k = 1.06 } else { $k = 0.98 }
    } else {
      if ($s -le 16) { $k = 1.10 } elseif ($s -le 24) { $k = 1.04 } else { $k = 1.0 }
    }
    Draw-Logo $g $color $k $s $lineHex
    $g.Dispose()
    # 256×256 以 PNG 压缩形式存入 ICO（Windows Vista+ 标准做法）；Explorer 大图标/高 DPI 视图优先读取 256 条目
    if ($s -ge 256) {
      $pms = New-Object System.IO.MemoryStream
      $bmp.Save($pms, [System.Drawing.Imaging.ImageFormat]::Png)
      $entries += , @($s, $pms.ToArray())
      $bmp.Dispose()
      continue
    }
    $r = New-Object System.Drawing.Rectangle 0, 0, $s, $s
    $d = $bmp.LockBits($r, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $px = New-Object byte[] ($d.Stride * $s)
    $stride = $d.Stride
    [System.Runtime.InteropServices.Marshal]::Copy($d.Scan0, $px, 0, $px.Length)
    $bmp.UnlockBits($d)
    $bmp.Dispose()
    $maskStride = [int]([Math]::Ceiling($s / 8.0 / 4.0) * 4)
    $ms = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter $ms
    $bw.Write([uint32]40); $bw.Write([int32]$s); $bw.Write([int32]($s * 2))
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]0)
    $bw.Write([uint32]($s * $s * 4 + $maskStride * $s)); $bw.Write([int32]0); $bw.Write([int32]0)
    $bw.Write([uint32]0); $bw.Write([uint32]0)
    for ($y = $s - 1; $y -ge 0; $y--) { $bw.Write($px, $y * $stride, $s * 4) }
    for ($y = $s - 1; $y -ge 0; $y--) {
      $row = New-Object byte[] $maskStride
      for ($x = 0; $x -lt $s; $x++) {
        if ($px[$y * $stride + $x * 4 + 3] -eq 0) { $row[[int][Math]::Floor($x / 8)] = $row[[int][Math]::Floor($x / 8)] -bor (1 -shl (7 - ($x % 8))) }
      }
      $bw.Write($row, 0, $maskStride)
    }
    $bw.Flush()
    $entries += , @($s, $ms.ToArray())
  }
  # 256 预览 PNG
  $b2 = New-Object System.Drawing.Bitmap 256, 256, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g2 = [System.Drawing.Graphics]::FromImage($b2)
  $g2.ScaleTransform([float](256 / 1024.0), [float](256 / 1024.0))
  Draw-Logo $g2 $color 1.0 256 $lineHex
  $g2.Dispose()
  $b2.Save($outPng, [System.Drawing.Imaging.ImageFormat]::Png)
  $b2.Dispose()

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
  [System.IO.File]::WriteAllBytes($outIco, $out.ToArray())
  Write-Host "$(Split-Path -Leaf $outIco): $((Get-Item $outIco).Length) bytes"
}

Build-Ico (Join-Path $root 'pshop.ico') (Join-Path $root 'pshop_icon_256.png') $true $false
Build-Ico (Join-Path $root 'pshop_line.ico') (Join-Path $root 'pshop_line_256.png') $false $true '#000000'
Build-Ico (Join-Path $root 'pshop_line_light.ico') (Join-Path $root 'pshop_line_light_256.png') $false $true '#F2F5FC'