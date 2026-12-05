<#
.SYNOPSIS
    Publishes the Nivora repository and release packages to https://github.com/i7anStudio/nivora
#>
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$Git = "C:\Program Files\Git\cmd\git.exe"
$Gh  = "$env:LOCALAPPDATA\Programs\gh\bin\gh.exe"

& $Gh auth status 2>$null
if ($LASTEXITCODE -ne 0) {
    Write-Host "==> Please sign in to GitHub (i7anStudio) in your browser..." -ForegroundColor Cyan
    & $Gh auth login --hostname github.com --git-protocol https --web --scopes "repo,workflow"
}

Write-Host "==> Creating repository https://github.com/i7anStudio/nivora (if not already created)..." -ForegroundColor Cyan
& $Gh repo view i7anStudio/nivora 2>$null
if ($LASTEXITCODE -ne 0) {
    & $Gh repo create i7anStudio/nivora --public `
        --description "Modern, native MAMP PRO-style local web server manager (Apache, PHP, MySQL, phpMyAdmin, HTTPS) for Windows — built in Rust by i7anStudio" `
        --homepage "https://github.com/i7anStudio/nivora" `
        --source=. --remote=origin --push
} else {
    & $Git remote remove origin 2>$null
    & $Git remote add origin "https://github.com/i7anStudio/nivora.git"
    & $Gh auth setup-git
    & $Git push -u origin main
}

Write-Host "==> Pushing v0.1.0 tag (triggers GitHub Actions Inno Setup Release build)..." -ForegroundColor Cyan
& $Git push origin v0.1.0

$Assets = Get-ChildItem "$Root\dist\*.zip", "$Root\dist\*.exe" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
if ($Assets) {
    Write-Host "==> Uploading release packages to GitHub Release v0.1.0..." -ForegroundColor Cyan
    & $Gh release view v0.1.0 --repo i7anStudio/nivora 2>$null
    if ($LASTEXITCODE -ne 0) {
        & $Gh release create v0.1.0 $Assets --repo i7anStudio/nivora --title "Nivora v0.1.0 — Initial Release" --notes-file "$Root\CHANGELOG.md"
    } else {
        & $Gh release upload v0.1.0 $Assets --repo i7anStudio/nivora --clobber
    }
}

Write-Host "`n==> Published successfully: https://github.com/i7anStudio/nivora" -ForegroundColor Green
