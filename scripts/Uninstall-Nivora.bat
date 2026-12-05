@echo off
setlocal
title Uninstall Nivora
echo ========================================================
echo   Uninstalling Nivora from %LOCALAPPDATA%\Programs\Nivora
echo   (Your websites in %USERPROFILE%\Nivora\htdocs are kept)
echo ========================================================
echo.

taskkill /F /IM nivora.exe >nul 2>&1

del /F /Q "%APPDATA%\Microsoft\Windows\Start Menu\Programs\Nivora.lnk" >nul 2>&1
powershell -NoProfile -Command "Remove-Item -Force -ErrorAction SilentlyContinue \"$([Environment]::GetFolderPath('Desktop'))\Nivora.lnk\""

if exist "%LOCALAPPDATA%\Programs\Nivora" (
    echo Removing %LOCALAPPDATA%\Programs\Nivora ...
    cmd /c "ping 127.0.0.1 -n 2 >nul & rmdir /S /Q \"%LOCALAPPDATA%\Programs\Nivora\""
)

echo Nivora has been uninstalled.
pause
