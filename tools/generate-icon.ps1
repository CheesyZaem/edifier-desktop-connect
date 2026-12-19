Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool DestroyIcon(System.IntPtr handle);'

$iconSize = 256
$sourcePath = Join-Path $PSScriptRoot '..\assets\edifier-mark.png'
$bitmap = New-Object System.Drawing.Bitmap($iconSize, $iconSize, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
$graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
$graphics.Clear([System.Drawing.Color]::Transparent)

$source = [System.Drawing.Image]::FromFile($sourcePath)
try {
    $graphics.DrawImage($source, 0, 0, $iconSize, $iconSize)
}
finally {
    $source.Dispose()
}

$assetsPath = Join-Path $PSScriptRoot '..\assets'
$pngPath = Join-Path $assetsPath 'edifier-icon.png'
$bitmap.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)

$svg = @'
<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <image width="512" height="512" href="edifier-mark.png" />
</svg>
'@
[System.IO.File]::WriteAllText((Join-Path $assetsPath 'edifier-icon.svg'), $svg.Trim() + "`n", [System.Text.UTF8Encoding]::new($false))

$iconHandle = $bitmap.GetHicon()
$icon = [System.Drawing.Icon]::FromHandle($iconHandle)
$stream = [System.IO.File]::Create((Join-Path $assetsPath 'edifier-icon.ico'))
try {
    $icon.Save($stream)
}
finally {
    $stream.Dispose()
    $icon.Dispose()
    [void][Win32.NativeMethods]::DestroyIcon($iconHandle)
}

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
[System.IO.File]::WriteAllBytes((Join-Path $assetsPath 'edifier-icon.rgba'), $rgba)

$graphics.Dispose()
$bitmap.Dispose()
