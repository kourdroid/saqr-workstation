# Locates Visual Studio Build Tools and the Windows SDK for building SAQR Studio.
# Requires the "Desktop development with C++" workload (MSVC v143 + Windows SDK).
. "$PSScriptRoot\..\env.ps1"
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
$env:CARGO_BUILD_JOBS = '4'

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) {
    throw 'Visual Studio Build Tools not found. Install the "Desktop development with C++" workload first.'
}
$root = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $root) { throw 'MSVC C++ build tools not found in any Visual Studio installation.' }
$vc = Get-ChildItem (Join-Path $root 'VC\Tools\MSVC') -Directory | Sort-Object Name -Descending | Select-Object -First 1
$kits = "${env:ProgramFiles(x86)}\Windows Kits\10"
$v = Get-ChildItem (Join-Path $kits 'Lib') -Directory | Sort-Object Name -Descending | Select-Object -First 1
if (-not $vc -or -not $v) { throw 'MSVC tools or Windows SDK not found.' }
$vc = $vc.FullName
$v = $v.Name

$env:WindowsSdkDir = "$kits\"
$env:WindowsSDKVersion = "$v\"
$env:VCToolsInstallDir = "$vc\"
$env:Path = "$vc\bin\Hostx64\x64;$kits\bin\$v\x64;$env:Path"
$env:LIB = "$vc\lib\x64;$kits\Lib\$v\ucrt\x64;$kits\Lib\$v\um\x64"
$env:INCLUDE = "$vc\include;$kits\Include\$v\ucrt;$kits\Include\$v\shared;$kits\Include\$v\um;$kits\Include\$v\winrt"
$env:GPUI_FXC_PATH = "$kits\bin\$v\x64\fxc.exe"
$env:RC = "$kits\bin\$v\x64\rc.exe"
