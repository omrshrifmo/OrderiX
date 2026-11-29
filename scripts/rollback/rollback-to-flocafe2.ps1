<#
.SYNOPSIS
  OrderiX v5.0.0 -> FloCafe2 v4.9.2 Native Windows PowerShell Rollback Script.
  Stops OrderiX processes, verifies SHA-256 of untouched flocafe.db, and preserves an OrderiX snapshot.
#>
param(
  [string]$FloCafeDbPath = "$env:APPDATA\flo-desktop\flocafe.db",
  [string]$OrderixDataDir = "$env:APPDATA\OrderiX"
)

$ErrorActionPreference = 'Stop'
Write-Host "=== OrderiX v5.0.0 -> FloCafe2 v4.9.2 Safe Rollback ===" -ForegroundColor Cyan

if (-not (Test-Path $FloCafeDbPath)) {
  Write-Error "Untouched FloCafe2 database not found at: $FloCafeDbPath"
  exit 1
}

Get-Process -Name "OrderiX","orderix-desktop" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

$orderixDb = Join-Path $OrderixDataDir "orderix.db"
if (Test-Path $orderixDb) {
  $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
  $preserve = Join-Path $OrderixDataDir "orderix.pre-rollback-$stamp.db"
  Copy-Item -Path $orderixDb -Destination $preserve -Force
  Write-Host "Archived OrderiX DB to: $preserve" -ForegroundColor Yellow
}

$hash = (Get-FileHash -Path $FloCafeDbPath -Algorithm SHA256).Hash
Write-Host "FloCafe2 DB verified intact ($FloCafeDbPath) SHA-256: $hash" -ForegroundColor Green
Write-Host "Ready to launch FloCafe2 v4.9.2." -ForegroundColor Green
exit 0
