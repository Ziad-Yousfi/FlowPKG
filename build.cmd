@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" %*
set "RC=%ERRORLEVEL%"
if %RC% equ 0 (
    echo.
    echo Build OK: "%~dp0target\release\flowpkg.exe"
) else (
    echo.
    echo Build FAILED with exit code %RC%.
)
rem Keep the window open when the script is started by double-click (parent = explorer.exe).
for /f %%P in ('powershell.exe -NoProfile -Command "(Get-CimInstance Win32_Process -Filter ('ProcessId=' + (Get-CimInstance Win32_Process -Filter ('ProcessId=' + $PID)).ParentProcessId)).Name"') do set "PARENT=%%P"
if /i "%PARENT%"=="explorer.exe" pause
exit /b %RC%
