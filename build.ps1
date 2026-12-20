param(
    [switch]$Offline
)
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    $extra = @()
    if ($Offline) { $extra += "--offline" }
    cargo test --release --locked @extra
    if ($LASTEXITCODE) { throw "Tests failed" }
    cargo build --release --locked @extra
    if ($LASTEXITCODE) { throw "Build failed" }
    $dest = New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot "dist\FeatherWall-0.8.1")
    Copy-Item "target\release\featherwall.exe" (Join-Path $dest.FullName "FeatherWall.exe")
    Copy-Item "README.md", "LICENSE", "THIRD-PARTY.txt" -Destination $dest.FullName
    Get-Item (Join-Path $dest.FullName "FeatherWall.exe") | Select-Object FullName, Length
} finally {
    Pop-Location
}
