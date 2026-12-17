$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    $flags = @("-std=c++17","-O2","-Wall","-Wextra","-Werror","-municode","-static","-s","-DUNICODE","-D_UNICODE","-D_WIN32_WINNT=0x0601")
    & g++ @flags -DTEST controller.cpp -o checks.exe -lshell32 -luser32
    if ($LASTEXITCODE) { throw "Test compilation failed" }
    & .\checks.exe
    if ($LASTEXITCODE) { throw "Checks failed" }
    & g++ @flags -mwindows controller.cpp -o WorkstationController.exe -lshell32 -luser32
    if ($LASTEXITCODE) { throw "Build failed. Exit the tray app before rebuilding." }
} finally { Pop-Location }
