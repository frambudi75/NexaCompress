$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $Root "target\release"
$InstallDir = Join-Path $env:LOCALAPPDATA "NexaCompress"

if (-not (Test-Path (Join-Path $BinDir "nxc-gui.exe"))) {
    Write-Host "Building release binaries..."
    Push-Location $Root
    cargo build --release --bin nxc --bin nxc-gui --bin nxc-service
    if ($LASTEXITCODE -ne 0) { Pop-Location; exit 1 }
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
foreach ($exe in @("nxc.exe", "nxc-gui.exe", "nxc-service.exe")) {
    $src = Join-Path $BinDir $exe
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $InstallDir $exe) -Force
    }
}
Copy-Item (Join-Path $PSScriptRoot "uninstall.ps1") (Join-Path $InstallDir "uninstall.ps1") -Force

$GuiExe = Join-Path $InstallDir "nxc-gui.exe"

# Add to User PATH if not already present.
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($userPath -split ';' | Where-Object { $_ -eq $InstallDir })) {
    $newPath = if ($userPath) { "$userPath;$InstallDir" } else { $InstallDir }
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
}

# Create Start Menu and Desktop shortcuts.
$ws = New-Object -ComObject WScript.Shell
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
foreach ($dir in @($startMenu, [Environment]::GetFolderPath("Desktop"))) {
    $sc = $ws.CreateShortcut((Join-Path $dir "NexaCompress.lnk"))
    $sc.TargetPath = $GuiExe
    $sc.WorkingDirectory = $InstallDir
    $sc.Description = "NexaCompress Lossless Compression"
    $sc.Save()
}

# Register per-user Windows Explorer right-click menu and .nxc file association.
& reg add "HKCU\Software\Classes\*\shell\NexaCompress" /ve /t REG_SZ /d "Compress with NexaCompress (.nxc)" /f | Out-Null
& reg add "HKCU\Software\Classes\*\shell\NexaCompress" /v "Icon" /t REG_SZ /d $GuiExe /f | Out-Null
& reg add "HKCU\Software\Classes\*\shell\NexaCompress\command" /ve /t REG_SZ /d "`"$GuiExe`" --compress `"%1`"" /f | Out-Null

& reg add "HKCU\Software\Classes\Directory\shell\NexaCompress" /ve /t REG_SZ /d "Compress folder with NexaCompress (.nxc)" /f | Out-Null
& reg add "HKCU\Software\Classes\Directory\shell\NexaCompress" /v "Icon" /t REG_SZ /d $GuiExe /f | Out-Null
& reg add "HKCU\Software\Classes\Directory\shell\NexaCompress\command" /ve /t REG_SZ /d "`"$GuiExe`" --compress `"%1`"" /f | Out-Null

& reg add "HKCU\Software\Classes\.nxc" /ve /t REG_SZ /d "NexaCompress.Archive" /f | Out-Null
& reg add "HKCU\Software\Classes\NexaCompress.Archive" /ve /t REG_SZ /d "NexaCompress Archive" /f | Out-Null
& reg add "HKCU\Software\Classes\NexaCompress.Archive\shell\extract" /ve /t REG_SZ /d "Extract with NexaCompress" /f | Out-Null
& reg add "HKCU\Software\Classes\NexaCompress.Archive\shell\extract\command" /ve /t REG_SZ /d "`"$GuiExe`" --extract `"%1`"" /f | Out-Null
& reg add "HKCU\Software\Classes\NexaCompress.Archive\shell\open\command" /ve /t REG_SZ /d "`"$GuiExe`" --extract `"%1`"" /f | Out-Null

# Add Programs & Features uninstall entry.
$uninstKey = "HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\NexaCompress"
$uninstCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$InstallDir\uninstall.ps1`""
& reg add $uninstKey /v "DisplayName" /t REG_SZ /d "NexaCompress 0.9.1" /f | Out-Null
& reg add $uninstKey /v "DisplayVersion" /t REG_SZ /d "0.9.1" /f | Out-Null
& reg add $uninstKey /v "Publisher" /t REG_SZ /d "NexaCompress Authors" /f | Out-Null
& reg add $uninstKey /v "UninstallString" /t REG_SZ /d $uninstCmd /f | Out-Null
& reg add $uninstKey /v "DisplayIcon" /t REG_SZ /d $GuiExe /f | Out-Null

Write-Host "NexaCompress berhasil di-install ke: $InstallDir"
Write-Host "Shortcut Desktop, Start Menu, PATH, dan menu klik kanan Explorer sudah aktif."
