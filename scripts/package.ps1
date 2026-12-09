<#
.SYNOPSIS
    Builds Nivora in release mode and creates ready-to-distribute packages in .\dist\:
      1. .\dist\Nivora-Setup-<version>-x64.exe  (if Inno Setup ISCC.exe is installed)
      2. .\dist\Nivora-Full-<version>-x64.zip   (includes Install-Nivora.bat + Apache/PHP/MySQL)
      3. .\dist\Nivora-Lite-<version>-x64.zip   (nivora.exe only, lightweight download)

.USAGE
    powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1
    powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1 -SkipStacks
#>
param(
    [switch]$SkipStacks,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

# Read version from Cargo.toml
$CargoToml = Get-Content "$Root\Cargo.toml" -Raw
if ($CargoToml -match 'version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    $Version = "0.1.0"
}

Write-Host "==> Nivora v$Version packager" -ForegroundColor Cyan

if (-not $SkipBuild) {
    Write-Host "==> Building release binary (cargo build --release)..." -ForegroundColor Cyan
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
}

$Exe = "$Root\target\release\nivora.exe"
if (-not (Test-Path $Exe)) {
    throw "Release binary not found at $Exe"
}

$Dist = "$Root\dist"
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

# 1. Lite package (app + empty stacks layout)
$LiteStage = "$Dist\stage-lite\Nivora"
if (Test-Path "$Dist\stage-lite") { Remove-Item -Recurse -Force "$Dist\stage-lite" }
New-Item -ItemType Directory -Force -Path "$LiteStage\stacks\apache", "$LiteStage\stacks\php", "$LiteStage\stacks\mysql", "$LiteStage\stacks\python" | Out-Null
Copy-Item $Exe "$LiteStage\nivora.exe"
Copy-Item "$Root\README.md", "$Root\LICENSE", "$Root\NOTICE" $LiteStage -ErrorAction SilentlyContinue
Copy-Item "$Root\scripts\Install-Nivora.bat", "$Root\scripts\Uninstall-Nivora.bat" $LiteStage

$LiteZip = "$Dist\Nivora-Lite-$Version-x64.zip"
if (Test-Path $LiteZip) { Remove-Item -Force $LiteZip }
Write-Host "==> Creating $LiteZip ..." -ForegroundColor Cyan
tar.exe -a -cf $LiteZip -C "$Dist\stage-lite" Nivora
Remove-Item -Recurse -Force "$Dist\stage-lite"

# 2. Full package (bundling Apache24, php, mysql if available)
if (-not $SkipStacks -and ((Test-Path "$Root\Apache24") -or (Test-Path "$Root\php") -or (Test-Path "$Root\mysql"))) {
    $FullStage = "$Dist\stage-full\Nivora"
    if (Test-Path "$Dist\stage-full") { Remove-Item -Recurse -Force "$Dist\stage-full" }
    New-Item -ItemType Directory -Force -Path "$FullStage\stacks\apache", "$FullStage\stacks\php", "$FullStage\stacks\mysql", "$FullStage\stacks\python" | Out-Null
    Copy-Item $Exe "$FullStage\nivora.exe"
    Copy-Item "$Root\README.md", "$Root\LICENSE", "$Root\NOTICE" $FullStage -ErrorAction SilentlyContinue
    Copy-Item "$Root\scripts\Install-Nivora.bat", "$Root\scripts\Uninstall-Nivora.bat" $FullStage

    if (Test-Path "$Root\Apache24") {
        Write-Host "    Bundling Apache24..."
        Copy-Item -Recurse "$Root\Apache24" "$FullStage\stacks\apache\Apache24"
    }
    if (Test-Path "$Root\php") {
        Write-Host "    Bundling PHP..."
        Copy-Item -Recurse "$Root\php" "$FullStage\stacks\php\php-bundled"
    }
    if (Test-Path "$Root\mysql") {
        Write-Host "    Bundling MySQL..."
        Copy-Item -Recurse "$Root\mysql" "$FullStage\stacks\mysql\mysql-bundled"
    }
    if (Test-Path "$Root\phpmyadmin") {
        Write-Host "    Bundling phpMyAdmin..."
        Copy-Item -Recurse "$Root\phpmyadmin" "$FullStage\phpmyadmin"
    }

    $FullZip = "$Dist\Nivora-Full-$Version-x64.zip"
    if (Test-Path $FullZip) { Remove-Item -Force $FullZip }
    Write-Host "==> Creating $FullZip ..." -ForegroundColor Cyan
    tar.exe -a -cf $FullZip -C "$Dist\stage-full" Nivora
    Remove-Item -Recurse -Force "$Dist\stage-full"
}

# 3. Inno Setup installer (.exe) if ISCC.exe is installed
$IsccCandidates = @(
    (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) }

if ($IsccCandidates.Count -gt 0) {
    $Iscc = $IsccCandidates[0]
    Write-Host "==> Building Setup Wizard with Inno Setup ($Iscc)..." -ForegroundColor Cyan
    & $Iscc "/DMyAppVersion=$Version" "$Root\installer\nivora.iss"
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed" }
} else {
    Write-Host "==> Note: Inno Setup 6 (ISCC.exe) not found locally; skipped .exe wizard (ZIP + Install-Nivora.bat created). Install Inno Setup 6 or push a tag to GitHub Actions to build Nivora-Setup.exe." -ForegroundColor Yellow
}

Write-Host "`n==> Done! Output packages in ${Dist}:" -ForegroundColor Green
Get-ChildItem $Dist | Format-Table Name, @{Label="Size (MB)";Expression={[math]::Round($_.Length / 1MB, 2)}}
