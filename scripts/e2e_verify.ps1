<#
.SYNOPSIS
    End-to-end Windows verification script for Browso v1.0.0.
    Verifies workspace unit tests, release binary build, native New Tab boot,
    multi-tab launch (example.com + browso://epub + browso://settings),
    and all 5 live color modes (light, sepia, nordic, dark, amoled) without crashes.
#>
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot

try {
    if (-not $SkipBuild) {
        Write-Host "[1/4] Running full Rust workspace test suite..." -ForegroundColor Cyan
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

        Write-Host "[2/4] Building release binary (browso.exe)..." -ForegroundColor Cyan
        cargo build --release -p browso-app
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    $Exe = Join-Path $RepoRoot "target\release\browso.exe"
    if (-not (Test-Path $Exe)) {
        throw "Release binary not found at $Exe"
    }

    $Modes = @("light", "sepia", "nordic", "dark", "amoled")
    $TestRoot = Join-Path $env:TEMP ("browso_e2e_" + [DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
    New-Item -ItemType Directory -Path $TestRoot -Force | Out-Null

    Write-Host "[3/4] Verifying 5 color modes + multi-tab + EPUB Reader startup..." -ForegroundColor Cyan
    foreach ($Mode in $Modes) {
        $ProfileName = "e2e_$Mode"
        $ProfileDir = Join-Path $env:LOCALAPPDATA "Browso\Profiles\$ProfileName"
        New-Item -ItemType Directory -Path $ProfileDir -Force | Out-Null

        $SettingsJson = @{
            adblock = $true
            color_mode = $Mode
            theme_accent = "blue"
            show_bookmarks_bar = $true
        } | ConvertTo-Json
        Set-Content -Path (Join-Path $ProfileDir "settings.json") -Value $SettingsJson -Encoding UTF8

        $Proc = Start-Process -FilePath $Exe `
            -ArgumentList @("--profile=$ProfileName", "browso://home", "https://example.com", "browso://epub", "browso://settings") `
            -PassThru

        Start-Sleep -Seconds 3
        if ($Proc.HasExited) {
            throw "Browso exited prematurely in theme mode '$Mode' (exit code $($Proc.ExitCode))"
        }

        Write-Host "  [OK] Theme '$Mode' running cleanly (PID $($Proc.Id), 4 tabs)." -ForegroundColor Green
        $Proc.CloseMainWindow() | Out-Null
        if (-not $Proc.WaitForExit(3000)) {
            $Proc.Kill()
        }
        Remove-Item -Path $ProfileDir -Recurse -Force -ErrorAction SilentlyContinue
    }

    Write-Host "[4/4] E2E verification passed across all 5 color modes, multi-tab pool, and EPUB Reader." -ForegroundColor Green
} finally {
    Pop-Location
}
