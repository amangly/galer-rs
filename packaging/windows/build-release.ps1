param(
    [string]$Version = "0.1.2",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$DistDir = Join-Path $RepoRoot "dist"

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "Building release binaries (galer-desktop, galer-cli)..."
        cargo build --release -p galer-desktop -p galer-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    }

    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null

    # 1. Build portable ZIP bundle
    $stageDir = Join-Path $DistDir "stage-portable"
    if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

    Copy-Item (Join-Path $RepoRoot "target\release\galer-desktop.exe") $stageDir
    Copy-Item (Join-Path $RepoRoot "target\release\galer-cli.exe") $stageDir
    Copy-Item (Join-Path $RepoRoot "assets\galer-icon.ico") $stageDir
    Copy-Item (Join-Path $RepoRoot "LICENSE") $stageDir
    Copy-Item (Join-Path $RepoRoot "README.md") $stageDir

    $zipName = "GALER-$Version-windows-x64-portable.zip"
    $zipPath = Join-Path $DistDir $zipName
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -CompressionLevel Optimal
    Remove-Item $stageDir -Recurse -Force

    # 2. Compile Inno Setup Windows installer
    $iscc = @(
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1

    if (-not $iscc) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install via: winget install JRSoftware.InnoSetup"
    }

    $issPath = Join-Path $RepoRoot "packaging\windows\galer.iss"
    Write-Host "Compiling Windows installer via $iscc..."
    & $iscc "/DAppVersion=$Version" $issPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

    # 3. Generate SHA256SUMS.txt
    $setupName = "GALER-Setup-$Version-x64.exe"
    $setupPath = Join-Path $DistDir $setupName
    $sumPath = Join-Path $DistDir "SHA256SUMS.txt"

    $lines = @()
    foreach ($f in @($setupPath, $zipPath)) {
        if (-not (Test-Path $f)) { throw "Missing release artifact: $f" }
        $hash = (Get-FileHash -Path $f -Algorithm SHA256).Hash.ToLowerInvariant()
        $name = [System.IO.Path]::GetFileName($f)
        $lines += "$hash  $name"
    }
    $lines | Set-Content -Path $sumPath -Encoding ASCII

    Write-Host ""
    Write-Host "Release artifacts ready in ${DistDir}:" -ForegroundColor Green
    Get-ChildItem $DistDir | Select-Object Name, @{Name="SizeMB";Expression={[Math]::Round($_.Length / 1MB, 2)}} | Format-Table -AutoSize
} finally {
    Pop-Location
}
