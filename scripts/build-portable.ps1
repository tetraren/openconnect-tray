$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
if ($Root -like "*\#vibe\*") {
    $AltRoot = $Root -replace "C:\\dev\\#vibe\\", "C:\dev.vibe\"
    if (Test-Path $AltRoot) {
        $Root = $AltRoot
    }
}
$DistDir = Join-Path $Root "dist"
$WorkDir = Join-Path (Split-Path -Parent $Root) "work"

$Npm = "C:\Program Files\nodejs\npm.cmd"
if (-not (Test-Path $Npm)) { $Npm = "npm" }

$Cargo = "C:\dev.vibe\.work\cargo\bin\cargo.exe"
if (-not (Test-Path $Cargo)) { $Cargo = "cargo" }

# Detect toolchain: prefer MSVC if link.exe is available, otherwise use MinGW GNU toolchain
$ToolchainArgs = @()
$HasLink = [bool](Get-Command "link.exe" -ErrorAction SilentlyContinue)
if (-not $HasLink) {
    $MingwBin = "C:\dev.vibe\.work\mingw64\bin"
    if (Test-Path $MingwBin) {
        $env:PATH = "$MingwBin;$env:PATH"
        $ToolchainArgs = @("+stable-x86_64-pc-windows-gnu")
        Write-Host "Using MinGW GNU toolchain ($MingwBin)" -ForegroundColor DarkGray
    }
}

Write-Host "=== 1. Building Frontend (Vite + TypeScript) ===" -ForegroundColor Cyan
Push-Location $Root
try {
    & $Npm run build
    if ($LASTEXITCODE -ne 0) { throw "Frontend build failed with code $LASTEXITCODE" }

    Write-Host "=== 2. Building Rust Release Binary (Tauri v2) ===" -ForegroundColor Cyan
    Push-Location (Join-Path $Root "src-tauri")
    try {
        & $Cargo @ToolchainArgs build --release --features custom-protocol
        if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed with code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }

    $ExeSrc = Join-Path $Root "src-tauri\target\release\openconnect-tray.exe"
    $WebViewDllSrc = Join-Path $Root "src-tauri\target\release\WebView2Loader.dll"
    if (-not (Test-Path $ExeSrc)) {
        throw "Built binary not found at $ExeSrc"
    }

    Write-Host "=== 3. Assembling Portable Output in dist/ ===" -ForegroundColor Cyan
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $DistDir "cli") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $DistDir "profiles") | Out-Null

    $LegacyExe = Join-Path $DistDir "openconnect-anyconnect-gui.exe"
    if (Test-Path $LegacyExe) { Remove-Item -Force $LegacyExe -ErrorAction SilentlyContinue }

    Copy-Item -Force $ExeSrc (Join-Path $DistDir "openconnect-tray.exe")
    if (Test-Path $WebViewDllSrc) {
        Copy-Item -Force $WebViewDllSrc (Join-Path $DistDir "WebView2Loader.dll")
    }
    $LicenseSrc = Join-Path $Root "LICENSE"
    if (Test-Path $LicenseSrc) {
        Copy-Item -Force $LicenseSrc (Join-Path $DistDir "LICENSE")
    }

    $CliReadme = @"
Положите сюда openconnect.exe и все его DLL-библиотеки (GnuTLS, Wintun и т.д.).
Либо просто запустите openconnect-tray.exe — при первом старте он сам предложит скачать официальный OpenConnect CLI в эту папку.
Также можно указать произвольный путь к openconnect.exe в окне «Настройки».
"@
    Set-Content -Path (Join-Path $DistDir "cli\README.txt") -Value $CliReadme -Encoding UTF8

    if (Test-Path $WorkDir) {
        New-Item -ItemType Directory -Force -Path (Join-Path $WorkDir "cli") | Out-Null
        New-Item -ItemType Directory -Force -Path (Join-Path $WorkDir "profiles") | Out-Null
        try {
            Copy-Item -Force $ExeSrc (Join-Path $WorkDir "openconnect-tray.exe")
            if (Test-Path $WebViewDllSrc) {
                Copy-Item -Force $WebViewDllSrc (Join-Path $WorkDir "WebView2Loader.dll")
            }
            Write-Host "Copied portable binary to $WorkDir" -ForegroundColor DarkGray
        } catch {
            Write-Host "WARNING: Could not overwrite $WorkDir\openconnect-tray.exe (is the app currently running?): $($_.Exception.Message)" -ForegroundColor Yellow
        }
    }

    $sizeMb = [Math]::Round((Get-Item (Join-Path $DistDir "openconnect-tray.exe")).Length / 1MB, 2)
    Write-Host "=== Portable build ready: $DistDir ($sizeMb MB) ===" -ForegroundColor Green
} finally {
    Pop-Location
}
