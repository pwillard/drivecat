@echo off
rem Test, build and package Drive Catalog.
rem Output: release\DriveCatalog-<version>\ and release\DriveCatalog-<version>.zip
setlocal
cd /d "%~dp0"

rem Visual Studio build tools when installed; otherwise rustup's gnullvm toolchain with an
rem LLVM-MinGW compiler (default: the one inside QB64-PE; set LLVM_MINGW to use another).
if exist "%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" goto :build
if not defined LLVM_MINGW set LLVM_MINGW=C:\Programs\qb64pe\internal\c\c_compiler
set TC=%USERPROFILE%\.rustup\toolchains\stable-x86_64-pc-windows-gnullvm\bin
if not exist "%LLVM_MINGW%\bin\x86_64-w64-mingw32-clang.exe" (
    echo No C compiler: install the Visual Studio C++ build tools or set LLVM_MINGW
    goto :fail
)
if not exist "%TC%\cargo.exe" (
    echo Run: rustup toolchain install stable-x86_64-pc-windows-gnullvm --force-non-host
    goto :fail
)
set PATH=%TC%;%LLVM_MINGW%\bin;%PATH%

:build
cargo test -q || goto :fail
cargo build --release || goto :fail

for /f "tokens=3 delims= " %%v in ('findstr /b /c:"version = " Cargo.toml') do set VER=%%~v
set NAME=DriveCatalog-%VER%
set OUT=release\%NAME%
if exist "%OUT%" rmdir /s /q "%OUT%"
mkdir "%OUT%" || goto :fail
copy /y target\release\DriveCatalog.exe "%OUT%\" >nul || goto :fail
copy /y target\release\drivecat.exe "%OUT%\" >nul || goto :fail
copy /y README.md "%OUT%\" >nul || goto :fail
copy /y LICENSE "%OUT%\" >nul || goto :fail

"%OUT%\drivecat.exe" --version || goto :fail
set DRIVECAT_SELFTEST_LOG=%TEMP%\drivecat_selftest.log
if exist "%DRIVECAT_SELFTEST_LOG%" del "%DRIVECAT_SELFTEST_LOG%"
start "" /wait "%OUT%\DriveCatalog.exe" --self-test
if errorlevel 1 (
    type "%DRIVECAT_SELFTEST_LOG%"
    goto :fail
)
echo GUI self-test passed

pushd release
if exist "%NAME%.zip" del "%NAME%.zip"
"%SystemRoot%\System32\tar.exe" -a -c -f "%NAME%.zip" "%NAME%" || (popd & goto :fail)
popd
echo Built %OUT% and release\%NAME%.zip
exit /b 0

:fail
echo BUILD FAILED
exit /b 1
