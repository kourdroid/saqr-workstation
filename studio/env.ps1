. "$PSScriptRoot\..\env.ps1"
$env:CARGO_HOME='D:\DevCache\saqr\cargo'
$env:TEMP='D:\DevCache\saqr\tmp'
$env:TMP=$env:TEMP
$env:CARGO_BUILD_JOBS='4'
$env:RUSTUP_TOOLCHAIN="stable-x86_64-pc-windows-msvc"
$vc="D:\DevCache\saqr\VC\Tools\MSVC\14.44.35207"
$kits="D:\DevCache\saqr\sdk\Windows Kits\10"
$v="10.0.26100.0"
$env:WindowsSdkDir="$kits\"
$env:WindowsSDKVersion="$v\"
$env:VCToolsInstallDir="$vc\"
$env:Path="$vc\bin\Hostx64\x64;$kits\bin\$v\x64;$env:Path"
$env:LIB="$vc\lib\x64;$kits\Lib\$v\ucrt\x64;$kits\Lib\$v\um\x64"
$env:INCLUDE="$vc\include;$kits\Include\$v\ucrt;$kits\Include\$v\shared;$kits\Include\$v\um;$kits\Include\$v\winrt"
$env:GPUI_FXC_PATH="$kits\bin\$v\x64\fxc.exe"
$env:RC="$kits\bin\$v\x64\rc.exe"
