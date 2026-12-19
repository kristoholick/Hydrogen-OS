# Run from PowerShell after setup.ps1. Keep one log for each build and test.
[CmdletBinding()]
param(
    [ValidateSet('1600x1000','1280x800','1920x1080')]
    [string]$Size = '1600x1000',
    [switch]$Bake,
    [switch]$Run
)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $out = 'build/visual'
    $assets = "$out/$Size"
    if (-not (Test-Path "$out/fonts/fonts.css")) {
        throw 'Prepare the visual tools first. See tools/visual/README.md.'
    }
    if ($Bake -or -not (Test-Path "$assets/ui/hits")) {
        $width, $height = $Size.Split('x')
        Write-Host "Rendering $Size Design Lab layers"
        node tools/visual/bake.mjs $width $height *> "$out/export-$Size.log"
        if ($LASTEXITCODE) { throw "Export failed. See $out/export-$Size.log" }
        & ./tools/wsl.ps1 make pack-ui "SIZE=$Size" *> "$out/pack-$Size.log"
        if ($LASTEXITCODE) { throw "Packing failed. See $out/pack-$Size.log" }
    }
    if ($Run) {
        Write-Host 'Starting Hydrogen in QEMU. Use F12 for the shell. Close the QEMU window to quit.'
        & ./tools/wsl.ps1 make run-desktop "SIZE=$Size" *> "$out/run-$Size.log"
        if ($LASTEXITCODE) { throw "QEMU ended with code $LASTEXITCODE. See $out/run-$Size.log" }
    } else {
        Write-Host "Testing $Size in QEMU"
        & ./tools/wsl.ps1 make test-desktop "SIZE=$Size" *> "$out/desktop-$Size.log"
        if ($LASTEXITCODE) { throw "Boot test failed. See $out/desktop-$Size.log" }
        Get-Content "$out/desktop-$Size.log" -Tail 2
        if ($Size -eq '1600x1000') {
            node tools/visual/check.mjs qemu *> "$out/qemu.log"
            Get-Content "$out/qemu.log"
            if ($LASTEXITCODE) { throw "Pixel comparison failed. See $out/qemu.log" }
        }
    }
} finally {
    Pop-Location
}
