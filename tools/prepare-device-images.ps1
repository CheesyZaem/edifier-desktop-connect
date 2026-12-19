Add-Type -AssemblyName System.Drawing

$sourceDirectory = Join-Path $PSScriptRoot '..\assets\devices'
$size = 360

foreach ($name in @('mr3', 'mr4-5', 'mr5', 'm60', 'm90', 's880db-mkii', 'r2750db-mkii')) {
    $source = Join-Path $sourceDirectory "$name.png"
    $output = Join-Path $sourceDirectory "$name.rgba"
    $original = [System.Drawing.Bitmap]::FromFile($source)
    $bitmap = [System.Drawing.Bitmap]::new($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.Clear([System.Drawing.Color]::Transparent)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.DrawImage($original, 0, 0, $size, $size)
        $rect = [System.Drawing.Rectangle]::new(0, 0, $size, $size)
        $data = $bitmap.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $bgra = [byte[]]::new($size * $size * 4)
            [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bgra, 0, $bgra.Length)
            $rgba = [byte[]]::new($bgra.Length)
            for ($i = 0; $i -lt $bgra.Length; $i += 4) {
                $rgba[$i] = $bgra[$i + 2]
                $rgba[$i + 1] = $bgra[$i + 1]
                $rgba[$i + 2] = $bgra[$i]
                $rgba[$i + 3] = $bgra[$i + 3]
            }
            [System.IO.File]::WriteAllBytes($output, $rgba)
        }
        finally { $bitmap.UnlockBits($data) }
    }
    finally {
        $graphics.Dispose()
        $bitmap.Dispose()
        $original.Dispose()
    }
}
