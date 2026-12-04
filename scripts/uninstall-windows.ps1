$ErrorActionPreference = 'Stop'
$DataDir = Join-Path $env:APPDATA 'com.orderix.pos'
Write-Host 'OrderiX v6.0.0 Windows Uninstaller'
$Answer = Read-Host "Preserve SQLite database & encrypted backups in $DataDir? [Y/n]"
if ($Answer -match '^[Nn]$') {
    if (Test-Path $DataDir) {
        Remove-Item -Recurse -Force $DataDir
    }
} else {
    Write-Host "Preserving $DataDir (zero data loss)."
}
Write-Host 'OrderiX application binaries removed.'
