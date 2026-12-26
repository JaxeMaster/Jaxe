# Called with verified display fields only. This is a Jaxe summary, not a site screenshot.
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$Sha256,
    [Parameter(Mandatory)][string]$Date,
    [Parameter(Mandatory)][string]$Counts,
    [Parameter(Mandatory)][string]$OutputPath
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$bitmap = [Drawing.Bitmap]::new(1280, 490)
$canvas = [Drawing.Graphics]::FromImage($bitmap)
function Write-ScanLine([string]$Text, [int]$Y, [int]$Size, [string]$Color, [string]$Face = 'Segoe UI') {
    $brush = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($Color))
    $font = [Drawing.Font]::new($Face, $Size, [Drawing.FontStyle]::Regular, [Drawing.GraphicsUnit]::Pixel)
    try {
        if ($canvas.MeasureString($Text, $font).Width -gt 1184) { throw 'Scan line too long' }
        $canvas.DrawString($Text, $font, $brush, 48, $Y)
    } finally {
        $font.Dispose()
        $brush.Dispose()
    }
}
try {
    $canvas.TextRenderingHint = [Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $canvas.Clear([Drawing.ColorTranslator]::FromHtml('#101C2C'))
    $canvas.FillRectangle([Drawing.Brushes]::Turquoise, 0, 0, 1280, 6)
    Write-ScanLine 'JAXE    /    RELEASE SCAN' 36 21 '#64E1D2' 'Segoe UI Semibold'
    Write-ScanLine $Package 76 41 '#FFFFFF' 'Segoe UI Semibold'
    Write-ScanLine "VirusTotal    /    $Date" 144 25 '#B8CBE3'
    Write-ScanLine $Counts 200 33 '#FFFFFF' 'Segoe UI Semibold'
    Write-ScanLine 'SHA-256' 288 19 '#64E1D2' 'Segoe UI Semibold'
    Write-ScanLine $Sha256 321 27 '#E1EEFA' 'Consolas'
    Write-ScanLine 'Jaxe summary of the archive report. Results can change. Open the live report in the release notes.' 407 23 '#B8CBE3'
    $bitmap.Save($OutputPath, [Drawing.Imaging.ImageFormat]::Png)
} finally {
    $canvas.Dispose()
    $bitmap.Dispose()
}
