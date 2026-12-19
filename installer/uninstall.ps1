$ErrorActionPreference = "SilentlyContinue"

$InstallDir = Join-Path $env:LOCALAPPDATA "NexaCompress"

foreach ($key in @(
    "HKCU\Software\Classes\*\shell\NexaCompress",
    "HKCU\Software\Classes\Directory\shell\NexaCompress",
    "HKCU\Software\Classes\.nxc",
    "HKCU\Software\Classes\NexaCompress.Archive",
    "HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\NexaCompress"
)) {
    & reg delete $key /f | Out-Null
}

$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
Remove-Item (Join-Path $startMenu "NexaCompress.lnk") -Force
Remove-Item (Join-Path ([Environment]::GetFolderPath("Desktop")) "NexaCompress.lnk") -Force

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath) {
    $filtered = ($userPath -split ';' | Where-Object { $_ -and $_ -ne $InstallDir }) -join ';'
    [Environment]::SetEnvironmentVariable("Path", $filtered, "User")
}

Remove-Item $InstallDir -Recurse -Force
Write-Host "NexaCompress telah di-uninstall."
