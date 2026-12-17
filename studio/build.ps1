# Build locally without stopping the controller or replacing the installed UI.
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    . .\env.ps1
    cargo fmt --check
    if ($LASTEXITCODE) { throw 'Studio formatting failed' }
    cargo clippy --release --locked --all-targets -- -D warnings
    if ($LASTEXITCODE) { throw 'Studio Clippy failed' }
    cargo test --release --locked
    if ($LASTEXITCODE) { throw 'Studio tests failed' }
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Studio build failed' }
    Get-FileHash .\target\release\saqr-studio.exe
} finally { Pop-Location }
