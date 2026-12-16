
@echo off
title Boogle Search Engine

cd /d "%~dp0"

echo =================================
echo       BOOGLE SEARCH ENGINE
echo =================================

echo.
echo [1/3] Building Forward Index...
cargo run --release --bin forward_index
if errorlevel 1 goto error

echo.
echo [2/3] Building Inverted Index...
cargo run --release --bin inverted_index
if errorlevel 1 goto error

echo.
echo [3/3] Starting Web Server...
echo Opening http://127.0.0.1:3000

start "" http://127.0.0.1:3000

cargo run --release --bin server
goto end

:error
echo.
echo ERROR: A program failed. Check the output above.
pause
exit /b 1

:end
pause
