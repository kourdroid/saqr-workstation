$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    if (!(Get-Command cargo -ErrorAction SilentlyContinue)) { . .\env.ps1 }
    cargo fmt --check
    if ($LASTEXITCODE) { throw "Format check failed" }
    cargo clippy --all-targets --locked -- -D warnings
    if ($LASTEXITCODE) { throw "Clippy failed" }
    cargo test --locked
    if ($LASTEXITCODE) { throw "Tests failed" }
    cargo build --locked --release
    if ($LASTEXITCODE) { throw "Build failed" }
    if (Get-Process saqr -ErrorAction SilentlyContinue) { throw "Exit SAQR via its tray menu before installing the new build." }
    Copy-Item -LiteralPath .\target\release\saqr-lab.exe -Destination .\saqr-lab.exe
    Copy-Item -LiteralPath .\target\release\saqr.exe -Destination .\SAQR.exe
    Get-FileHash .\SAQR.exe
} finally { Pop-Location }
