<#
.SYNOPSIS
    Installs or uninstalls GALER for the current Windows user without admin rights.
.EXAMPLE
    irm https://raw.githubusercontent.com/amangly/galer-rs/main/install.ps1 | iex
.EXAMPLE
    .\install.ps1 -Uninstall
#>
param(
    [string]$Version = "latest",
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\GALER"),
    [switch]$NoDesktopShortcut,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"
$Repo = "amangly/galer-rs"
$RegKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\GALER"

function Remove-FromUserPath([string]$Dir) {
    $cur = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $cur) { return }
    $parts = $cur -split ";" | Where-Object { $_ -and ($_.TrimEnd('\') -ine $Dir.TrimEnd('\')) }
    [Environment]::SetEnvironmentVariable("Path", ($parts -join ";"), "User")
}

function Add-ToUserPath([string]$Dir) {
    $cur = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = @()
    if ($cur) { $parts = $cur -split ";" | Where-Object { $_ } }
    if (-not ($parts | Where-Object { $_.TrimEnd('\') -ieq $Dir.TrimEnd('\') })) {
        $parts += $Dir
        [Environment]::SetEnvironmentVariable("Path", ($parts -join ";"), "User")
    }
}

if ($Uninstall) {
    Write-Host "Removing GALER from $InstallDir..."
    Get-Process galer-desktop -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300
    Remove-FromUserPath $InstallDir
    Remove-Item (Join-Path ([Environment]::GetFolderPath("Programs")) "GALER.lnk") -Force -ErrorAction SilentlyContinue
    Remove-Item (Join-Path ([Environment]::GetFolderPath("Desktop")) "GALER.lnk") -Force -ErrorAction SilentlyContinue
    Remove-Item $RegKey -Recurse -Force -ErrorAction SilentlyContinue
    if (Test-Path $InstallDir) {
        Remove-Item $InstallDir -Recurse -Force
    }
    Write-Host "GALER uninstalled." -ForegroundColor Green
    return
}

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$apiUrl = if ($Version -eq "latest") {
    "https://api.github.com/repos/$Repo/releases/latest"
} else {
    $tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
    "https://api.github.com/repos/$Repo/releases/tags/$tag"
}

Write-Host "Checking GitHub release ($Version)..."
$headers = @{ "User-Agent" = "galer-installer" }
$release = Invoke-RestMethod -Uri $apiUrl -Headers $headers
$tagVer = $release.tag_name.TrimStart("v")

$zipAsset = $release.assets | Where-Object { $_.name -like "GALER-*-windows-x64-portable.zip" } | Select-Object -First 1
if (-not $zipAsset) {
    throw "Could not find a Windows x64 portable archive on release $($release.tag_name)."
}
$sumAsset = $release.assets | Where-Object { $_.name -eq "SHA256SUMS.txt" } | Select-Object -First 1

$tmpDir = Join-Path $env:TEMP ("galer-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null

try {
    $zipPath = Join-Path $tmpDir $zipAsset.name
    Write-Host "Downloading $($zipAsset.name)..."
    Invoke-WebRequest -Uri $zipAsset.browser_download_url -OutFile $zipPath -UseBasicParsing

    if ($sumAsset) {
        $sumPath = Join-Path $tmpDir "SHA256SUMS.txt"
        Invoke-WebRequest -Uri $sumAsset.browser_download_url -OutFile $sumPath -UseBasicParsing
        $expectedLine = Get-Content $sumPath | Where-Object { $_ -match [regex]::Escape($zipAsset.name) } | Select-Object -First 1
        if ($expectedLine) {
            $expectedHash = ($expectedLine.Trim() -split "\s+")[0].ToLowerInvariant()
            $actualHash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($expectedHash -ne $actualHash) {
                throw "SHA-256 mismatch for $($zipAsset.name). Expected $expectedHash, got $actualHash."
            }
            Write-Host "SHA-256 verified."
        }
    }

    Get-Process galer-desktop -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    Expand-Archive -Path $zipPath -DestinationPath $InstallDir -Force

    # Save local uninstaller script for Apps & Features
    $uninstallScript = Join-Path $InstallDir "uninstall.ps1"
    @"
`$ErrorActionPreference = 'SilentlyContinue'
Get-Process galer-desktop | Stop-Process -Force
Start-Sleep -Milliseconds 300
`$cur = [Environment]::GetEnvironmentVariable('Path', 'User')
if (`$cur) {
    `$parts = `$cur -split ';' | Where-Object { `$_ -and (`$_.TrimEnd('\') -ine '$InstallDir'.TrimEnd('\')) }
    [Environment]::SetEnvironmentVariable('Path', (`$parts -join ';'), 'User')
}
Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'GALER.lnk') -Force
Remove-Item (Join-Path ([Environment]::GetFolderPath('Desktop')) 'GALER.lnk') -Force
Remove-Item '$RegKey' -Recurse -Force
Start-Process powershell.exe -WindowStyle Hidden -ArgumentList "-NoProfile -Command Start-Sleep -Milliseconds 400; Remove-Item '$InstallDir' -Recurse -Force"
"@ | Set-Content -Path $uninstallScript -Encoding UTF8

    $exePath = Join-Path $InstallDir "galer-desktop.exe"
    $iconPath = Join-Path $InstallDir "galer-icon.ico"
    $iconLoc = if (Test-Path $iconPath) { $iconPath } else { "$exePath,0" }

    $shell = New-Object -ComObject WScript.Shell
    $startShortcut = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath("Programs")) "GALER.lnk"))
    $startShortcut.TargetPath = $exePath
    $startShortcut.WorkingDirectory = $InstallDir
    $startShortcut.IconLocation = $iconLoc
    $startShortcut.Description = "GALER - Global Agentic Liquidity & Execution Router"
    $startShortcut.Save()

    if (-not $NoDesktopShortcut) {
        $deskShortcut = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath("Desktop")) "GALER.lnk"))
        $deskShortcut.TargetPath = $exePath
        $deskShortcut.WorkingDirectory = $InstallDir
        $deskShortcut.IconLocation = $iconLoc
        $deskShortcut.Description = "GALER - Global Agentic Liquidity & Execution Router"
        $deskShortcut.Save()
    }

    # Register in Windows Settings -> Installed Apps
    New-Item -Path $RegKey -Force | Out-Null
    Set-ItemProperty -Path $RegKey -Name "DisplayName" -Value "GALER"
    Set-ItemProperty -Path $RegKey -Name "DisplayVersion" -Value $tagVer
    Set-ItemProperty -Path $RegKey -Name "Publisher" -Value "AmangLy"
    Set-ItemProperty -Path $RegKey -Name "InstallLocation" -Value $InstallDir
    Set-ItemProperty -Path $RegKey -Name "DisplayIcon" -Value $exePath
    Set-ItemProperty -Path $RegKey -Name "URLInfoAbout" -Value "https://github.com/$Repo"
    Set-ItemProperty -Path $RegKey -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$uninstallScript`""
    Set-ItemProperty -Path $RegKey -Name "NoModify" -Value 1 -Type DWord
    Set-ItemProperty -Path $RegKey -Name "NoRepair" -Value 1 -Type DWord

    Add-ToUserPath $InstallDir

    Write-Host ""
    Write-Host "Installed GALER v$tagVer to $InstallDir" -ForegroundColor Green
    Write-Host "Launch from Start Menu, Desktop, or run: galer-desktop"
} finally {
    if (Test-Path $tmpDir) {
        Remove-Item $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
