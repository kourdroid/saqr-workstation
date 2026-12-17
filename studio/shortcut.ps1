# Recreate a per-user Start menu shortcut using the Studio vector mark.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$app = Join-Path $root 'saqr-studio.exe'
$icon = Join-Path $PSScriptRoot 'saqr.ico'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'SAQR Studio.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($link)
if ((Test-Path -LiteralPath $link) -and $shortcut.TargetPath -ne $app) { throw 'A different shortcut already exists' }
if (!(Test-Path -LiteralPath $app)) { throw 'Install SAQR Studio first' }
Add-Type -AssemblyName PresentationCore,WindowsBase
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'src\visual.rs') -Raw
if ($source -notmatch 'fill-rule="evenodd" d="([^"]+)"') { throw 'Missing Studio mark' }
$path = [Windows.Media.Geometry]::Parse($Matches[1])
$visual = New-Object Windows.Media.DrawingVisual
$context = $visual.RenderOpen()
$context.DrawRoundedRectangle([Windows.Media.BrushConverter]::new().ConvertFromString('#15191D'),$null,[Windows.Rect]::new(0,0,256,256),56,56)
$context.PushTransform([Windows.Media.TranslateTransform]::new(35,27))
$context.PushTransform([Windows.Media.ScaleTransform]::new(4.9,4.9))
$context.DrawGeometry([Windows.Media.BrushConverter]::new().ConvertFromString('#F0BB68'),$null,$path)
$context.Pop()
$context.Pop()
$context.Close()
$bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new(256,256,96,96,[Windows.Media.PixelFormats]::Pbgra32)
$bitmap.Render($visual)
$png = [Windows.Media.Imaging.PngBitmapEncoder]::new()
$png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bitmap))
$stream = [IO.MemoryStream]::new()
$png.Save($stream)
$writer = [IO.BinaryWriter]::new([IO.File]::Create($icon))
try {
    $writer.Write([byte[]]@(0,0,1,0,1,0,0,0,0,0,1,0,32,0))
    $writer.Write([int]$stream.Length)
    $writer.Write([int]22)
    $writer.Write($stream.ToArray())
} finally { $writer.Dispose(); $stream.Dispose() }
$shortcut.TargetPath = $app
$shortcut.WorkingDirectory = $root
$shortcut.IconLocation = "$icon,0"
$shortcut.Description = 'SAQR Studio | Workstation controller'
$shortcut.Save()
if ($shell.CreateShortcut($link).TargetPath -ne $app) { throw 'Shortcut verification failed' }
Write-Output $link
