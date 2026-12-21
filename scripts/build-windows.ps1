# Windows 11 一键构建便携版 + 安装版 (.exe)
$ErrorActionPreference = "Stop"

Write-Host "==> 1/4 Running unit tests..." -ForegroundColor Cyan
$env:RUSTFLAGS = "-Dwarnings"
cargo test --workspace

Write-Host "==> 2/4 Building release binaries (dock-app.exe + dock-watchdog.exe)..." -ForegroundColor Cyan
cargo build --release --bin dock-app --bin dock-watchdog

Write-Host "==> 3/4 Staging portable bundle in .\dist\ ..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path dist | Out-Null
Copy-Item target\release\dock-app.exe dist\ -Force
Copy-Item target\release\dock-watchdog.exe dist\ -Force
if (-not (Test-Path dist\config.toml)) {
    Copy-Item config.example.toml dist\config.toml
}
Copy-Item README.md dist\ -Force

Write-Host "==> 4/4 Building Inno Setup installer (.exe) if ISCC.exe is available..." -ForegroundColor Cyan
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (Test-Path $iscc) {
    & $iscc "/DMyAppVersion=1.0.0" "installer\windows11-dock.iss"
    Write-Host "Installer built in .\dist-installer\" -ForegroundColor Green
} else {
    Write-Host "Inno Setup 6 not installed locally; skipped .exe installer (portable build is ready in .\dist\)." -ForegroundColor Yellow
}

Write-Host "Done! Run .\dist\dock-app.exe or install from .\dist-installer\." -ForegroundColor Green
