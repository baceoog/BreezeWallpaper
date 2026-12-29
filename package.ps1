param([switch]$Fixed, [switch]$IconA)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    if (Test-Path .tools/cargo/bin/cargo.exe) { . .\env.ps1 }
    cargo build --release --locked -p breeze
    if ($LASTEXITCODE) { throw 'Release build failed' }

    # GPUI already embeds resource #1. Merge it instead of linking a second manifest.
    $exe = Join-Path $PSScriptRoot 'target\release\Breeze.exe'
    $original = Join-Path $PSScriptRoot 'target\release\gpui.manifest'
    $staged = Join-Path $PSScriptRoot 'target\release\Breeze.packaged.exe'
    mt.exe -nologo "-inputresource:$exe;#1" "-out:$original"
    if ($LASTEXITCODE) { throw 'Cannot extract GPUI manifest' }
    Copy-Item -LiteralPath $exe -Destination $staged
    mt.exe -nologo -manifest $original crates\breeze\compatibility.manifest "-outputresource:$staged;#1"
    if ($LASTEXITCODE) { throw 'Cannot embed desktop compatibility manifest' }
    mt.exe -nologo "-inputresource:$staged;#1" "-out:$original"
    if ($LASTEXITCODE) { throw 'Cannot verify packaged manifest' }
    $manifest = Get-Content -Raw -LiteralPath $original
    foreach ($item in 'Common-Controls','PerMonitorV2','8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a') {
        if (!$manifest.Contains($item)) { throw "Missing manifest entry: $item" }
    }
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    $output = if ($IconA) { 'dist\Breeze-A.exe' } elseif ($Fixed) { 'dist\Breeze-fixed.exe' } else { 'dist\Breeze.exe' }
    Copy-Item -LiteralPath $staged -Destination $output
    Get-Item $output | Select-Object FullName,Length
    Get-FileHash $output
} finally {
    Pop-Location
}
