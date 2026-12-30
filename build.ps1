[CmdletBinding()]
param([switch]$Test)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $Root

Write-Host "==> Checking formatting..." -ForegroundColor Cyan
cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt --check failed" }

if ($Test) {
    Write-Host "==> Running workspace tests..." -ForegroundColor Cyan
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo test --workspace failed" }
}

Write-Host "==> Building browso-app (release)..." -ForegroundColor Cyan
cargo build --release -p browso-app
if ($LASTEXITCODE -ne 0) { throw "browso-app release build failed" }

Write-Host "==> Building browso-setup (release)..." -ForegroundColor Cyan
cargo build --release -p browso-setup
if ($LASTEXITCODE -ne 0) { throw "browso-setup release build failed" }

$DistDir = Join-Path $Root "dist"
if (Test-Path $DistDir) { Remove-Item -Path $DistDir -Recurse -Force }
New-Item -ItemType Directory -Path $DistDir | Out-Null

Copy-Item (Join-Path $Root "target\release\browso.exe") (Join-Path $DistDir "Browso.exe")
Copy-Item (Join-Path $Root "target\release\browso-setup.exe") (Join-Path $DistDir "Browso-Setup.exe")
if (Test-Path (Join-Path $Root "assets")) {
    Copy-Item (Join-Path $Root "assets") (Join-Path $DistDir "assets") -Recurse
}

Write-Host "==> Secret-hygiene check..." -ForegroundColor Cyan
$Forbidden = @("google.json", ".env", ".env.local", "client_secret.json")
$Leaks = Get-ChildItem -Path $DistDir -Recurse -Force -File | Where-Object { $Forbidden -contains $_.Name.ToLowerInvariant() }
if ($Leaks) { throw "SECRET HYGIENE FAILURE: $($Leaks.FullName -join ', ')" }

Write-Host "==> Packaging Browso-Portable.zip..." -ForegroundColor Cyan
$Stage = Join-Path $env:TEMP ("browso-portable-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path (Join-Path $Stage "data") | Out-Null
Copy-Item (Join-Path $DistDir "Browso.exe") (Join-Path $Stage "Browso.exe")
Copy-Item (Join-Path $Root "LICENSE") (Join-Path $Stage "LICENSE")
if (Test-Path (Join-Path $DistDir "assets")) {
    Copy-Item (Join-Path $DistDir "assets") (Join-Path $Stage "assets") -Recurse
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($Stage, (Join-Path $DistDir "Browso-Portable.zip"))
Remove-Item -Path $Stage -Recurse -Force

Write-Host "==> Generating SHA256SUMS.txt..." -ForegroundColor Cyan
$Files = Get-ChildItem -Path $DistDir -File | Sort-Object Name | Where-Object { $_.Name -ne "SHA256SUMS.txt" }
$Sums = foreach ($f in $Files) { "$((Get-FileHash $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $($f.Name)" }
Set-Content -Path (Join-Path $DistDir "SHA256SUMS.txt") -Value $Sums -Encoding UTF8
Write-Host "==> Build complete: $DistDir" -ForegroundColor Green
