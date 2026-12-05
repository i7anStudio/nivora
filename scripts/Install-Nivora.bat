@echo off
setlocal
title Nivora Installer
echo ========================================================
echo   Installing Nivora to %LOCALAPPDATA%\Programs\Nivora
echo ========================================================
echo.

set "SRC=%~dp0"
set "DST=%LOCALAPPDATA%\Programs\Nivora"

if not exist "%SRC%nivora.exe" (
    echo ERROR: nivora.exe not found next to Install-Nivora.bat.
    pause
    exit /b 1
)

echo Copying files (this may take a moment if Apache/PHP/MySQL are bundled)...
robocopy "%SRC%." "%DST%" /E /NFL /NDL /NJH /NJS /NP /XF "portable.txt" >nul
if %ERRORLEVEL% GEQ 8 (
    echo ERROR: Failed to copy files to %DST%.
    pause
    exit /b 1
)

echo Creating Start Menu and Desktop shortcuts...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ws = New-Object -ComObject WScript.Shell; " ^
  "foreach ($p in @(\"$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Nivora.lnk\", \"$([Environment]::GetFolderPath('Desktop'))\Nivora.lnk\")) { " ^
  "  $s = $ws.CreateShortcut($p); $s.TargetPath = \"$env:LOCALAPPDATA\Programs\Nivora\nivora.exe\"; $s.WorkingDirectory = \"$env:LOCALAPPDATA\Programs\Nivora\"; $s.Description = 'Nivora Local Web Server Manager'; $s.Save() " ^
  "}"

echo.
echo Installation complete! Starting Nivora...
start "" "%DST%\nivora.exe"
exit /b 0
