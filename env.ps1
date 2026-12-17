$env:RUSTUP_HOME = [Environment]::GetEnvironmentVariable('RUSTUP_HOME','User')
$env:Path = "$HOME\.cargo\bin;$env:Path"
