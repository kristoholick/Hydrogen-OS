# Run from the Windows checkout. Dependencies stay local to this project.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $out = 'build/visual'
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    npm.cmd ci --prefix tools/visual --ignore-scripts --no-fund
    if ($LASTEXITCODE) { throw 'npm ci failed' }

    $python = "$out/venv/Scripts/python.exe"
    if (!(Test-Path -LiteralPath $python)) {
        python -m venv "$out/venv"
        if ($LASTEXITCODE) { throw 'Could not create the Python environment' }
    }
    & $python -m pip install --only-binary=:all: -r tools/visual/requirements.txt
    if ($LASTEXITCODE) { throw 'FontTools installation failed' }
    & $python tools/visual/fonts.py
    if ($LASTEXITCODE) { throw 'Font preparation failed' }

    # A fixed Chrome for Testing build keeps rasterization independent of desktop updates.
    $zip = "$out/chrome-shell.zip"
    $url = 'https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.59/win64/chrome-headless-shell-win64.zip'
    if (!(Test-Path -LiteralPath $zip)) {
        curl.exe --fail --silent --show-error --retry 2 --max-time 240 --output $zip $url
        if ($LASTEXITCODE) { throw 'Chrome for Testing download failed' }
    }
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne '634E2D077112B1E86F8CDEA50AAECD6C47E53C247009FE9C200C54AA281F2EA2') {
        throw "Unexpected browser archive. Check $zip before retrying."
    }
    Expand-Archive -LiteralPath $zip -DestinationPath "$out/browser" -Force
    npm.cmd --prefix tools/visual test
    if ($LASTEXITCODE) { throw 'Visual check failed' }

    $manifest = 'tools/visual/rust-check/Cargo.toml'
    & ./tools/wsl.ps1 "cargo build --locked --manifest-path $manifest --target x86_64-unknown-none"
    if ($LASTEXITCODE) { throw 'Graphics dependencies failed to build for Hydrogen' }
    & ./tools/wsl.ps1 "cargo test --locked --manifest-path $manifest --target x86_64-unknown-linux-gnu"
    if ($LASTEXITCODE) { throw 'Host graphics tests failed' }
} finally {
    Pop-Location
}
