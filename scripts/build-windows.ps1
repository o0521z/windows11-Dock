# Windows 11 一键构建并打包便携版到 .\dist\
$ErrorActionPreference = "Stop"

Write-Host "==> 1/3 Running unit tests..." -ForegroundColor Cyan
$env:RUSTFLAGS = "-Dwarnings"
cargo test --workspace

Write-Host "==> 2/3 Building release binaries (dock-app.exe + dock-watchdog.exe)..." -ForegroundColor Cyan
cargo build --release --bin dock-app --bin dock-watchdog

Write-Host "==> 3/3 Staging portable bundle in .\dist\ ..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path dist | Out-Null
Copy-Item target\release\dock-app.exe dist\ -Force
Copy-Item target\release\dock-watchdog.exe dist\ -Force
if (-not (Test-Path dist\config.toml)) {
    Copy-Item config.example.toml dist\config.toml
}
Copy-Item README.md dist\ -Force

Write-Host "Done! Run .\dist\dock-app.exe to start Windows 11 Dock." -ForegroundColor Green
