Add-Type -AssemblyName System.Drawing

$iconSize = 256
$bitmap = New-Object System.Drawing.Bitmap($iconSize, $iconSize, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
$graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
$graphics.Clear([System.Drawing.Color]::Transparent)

$tile = New-Object System.Drawing.Drawing2D.GraphicsPath
$radius = 48
$tile.AddArc(16, 16, $radius, $radius, 180, 90)
$tile.AddArc(192, 16, $radius, $radius, 270, 90)
$tile.AddArc(192, 192, $radius, $radius, 0, 90)
$tile.AddArc(16, 192, $radius, $radius, 90, 90)
$tile.CloseFigure()
$tileBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 18, 27, 43))
$graphics.FillPath($tileBrush, $tile)

$speakerBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 225, 235, 250))
$speakerPoints = [System.Drawing.Point[]]@(
    [System.Drawing.Point]::new(64, 104),
    [System.Drawing.Point]::new(98, 104),
    [System.Drawing.Point]::new(145, 68),
    [System.Drawing.Point]::new(157, 76),
    [System.Drawing.Point]::new(157, 180),
    [System.Drawing.Point]::new(145, 188),
    [System.Drawing.Point]::new(98, 152),
    [System.Drawing.Point]::new(64, 152)
)
$graphics.FillPolygon($speakerBrush, $speakerPoints)

$wavePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(255, 57, 211, 184), 12)
$wavePen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
$wavePen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
$graphics.DrawArc($wavePen, 128, 84, 72, 88, -58, 116)
$graphics.DrawArc($wavePen, 126, 57, 118, 142, -58, 116)

New-Item -ItemType Directory -Force -Path "assets" | Out-Null
$bitmap.Save("assets/edifier-icon.png", [System.Drawing.Imaging.ImageFormat]::Png)
$iconHandle = $bitmap.GetHicon()
$icon = [System.Drawing.Icon]::FromHandle($iconHandle)
$stream = [System.IO.File]::Create("assets/edifier-icon.ico")
$icon.Save($stream)
$stream.Dispose()

$rgba = [byte[]]::new($iconSize * $iconSize * 4)
$rect = New-Object System.Drawing.Rectangle(0, 0, $iconSize, $iconSize)
$data = $bitmap.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$bgra = [byte[]]::new($rgba.Length)
[System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bgra, 0, $bgra.Length)
$bitmap.UnlockBits($data)
for ($i = 0; $i -lt $bgra.Length; $i += 4) {
    $rgba[$i] = $bgra[$i + 2]
    $rgba[$i + 1] = $bgra[$i + 1]
    $rgba[$i + 2] = $bgra[$i]
    $rgba[$i + 3] = $bgra[$i + 3]
}
[System.IO.File]::WriteAllBytes("assets/edifier-icon.rgba", $rgba)

$icon.Dispose()
$graphics.Dispose()
$bitmap.Dispose()
