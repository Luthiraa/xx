# Run on a Windows host with its native release archive.
param([Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference = 'Stop'
$installer = Join-Path $PSScriptRoot '..\scripts\install.ps1'
$archiveFile = Get-Item -LiteralPath $Archive
$temp = Join-Path ([IO.Path]::GetTempPath()) ('xx-installer-test-' + [guid]::NewGuid())
$oldBin = $env:XX_BIN_DIR
$oldPath = $env:Path
$oldRelease = $env:XX_TEST_RELEASE
$oldTools = $env:XX_TEST_TOOLS
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')

try {
    $env:XX_BIN_DIR = Join-Path $temp 'installed xx'
    $env:XX_TEST_RELEASE = Join-Path $temp 'release'
    $env:XX_TEST_TOOLS = Join-Path $temp 'tools'
    $null = [IO.Directory]::CreateDirectory($env:XX_TEST_RELEASE)
    $null = [IO.Directory]::CreateDirectory($env:XX_TEST_TOOLS)
    $fixture = Join-Path $env:XX_TEST_RELEASE $archiveFile.Name
    Copy-Item -LiteralPath $archiveFile.FullName -Destination $fixture
    $hash = (Get-FileHash -LiteralPath $fixture).Hash
    "$hash  $($archiveFile.Name)" | Set-Content (Join-Path $env:XX_TEST_RELEASE 'SHA256SUMS') -Encoding ASCII

    @'
@echo off
if not "%~1"=="release" exit /b 2
if not "%~2"=="download" exit /b 2
if not "%~3"=="v0.2.1" exit /b 2
:next
if "%~1"=="" exit /b 2
if "%~1"=="--dir" goto copy
shift
goto next
:copy
copy /y "%XX_TEST_RELEASE%\xx-0.2.1-windows-x86_64.zip" "%~2\" >nul || exit /b 1
copy /y "%XX_TEST_RELEASE%\SHA256SUMS" "%~2\" >nul || exit /b 1
exit /b 0
'@ | Set-Content (Join-Path $env:XX_TEST_TOOLS 'gh.cmd') -Encoding ASCII

    @'
@echo off
if not "%~1"=="install" exit /b 2
if not "%~4"=="Gyan.FFmpeg" exit /b 2
copy /y "%SystemRoot%\System32\hostname.exe" "%XX_TEST_TOOLS%\ffmpeg.exe" >nul || exit /b 1
copy /y "%SystemRoot%\System32\hostname.exe" "%XX_TEST_TOOLS%\ffplay.exe" >nul || exit /b 1
exit /b 0
'@ | Set-Content (Join-Path $env:XX_TEST_TOOLS 'winget.cmd') -Encoding ASCII

    # Hide the runner's own app installations so the smoke test can exercise
    # the package-manager path without looking up or changing real packages.
    function Get-Command {
        [CmdletBinding()]
        param([string]$Name, [string]$CommandType)
        $extension = if ($Name -in @('gh', 'winget')) { '.cmd' } else { '' }
        $mock = Join-Path $env:XX_TEST_TOOLS ($Name + $extension)
        if (Test-Path -LiteralPath $mock) {
            Microsoft.PowerShell.Core\Get-Command $mock -CommandType Application
        }
    }

    $env:Path = "$env:XX_TEST_TOOLS;$oldPath"
    $null = [IO.Directory]::CreateDirectory($env:XX_BIN_DIR)
    $exe = Join-Path $env:XX_BIN_DIR 'xx.exe'
    [IO.File]::WriteAllText($exe, 'old executable')
    & $installer
    $identity = & $exe --version
    if ($LASTEXITCODE -ne 0 -or $identity -ne 'xx 0.2.1') { throw 'Installed binary failed to start.' }
    if (!(Test-Path -LiteralPath (Join-Path $env:XX_BIN_DIR 'xx-docs\THIRD-PARTY-NOTICES.txt'))) { throw 'Notices missing.' }
    if (!(Test-Path -LiteralPath (Join-Path $env:XX_TEST_TOOLS 'ffplay.exe'))) { throw 'Audio tools missing.' }

    # The documented bootstrap executes script text. Check repeat installs in that form.
    $installText = Get-Content -Raw -LiteralPath $installer
    & ([scriptblock]::Create($installText))
    if (@($env:Path -split ';' | Where-Object { $_ -eq $env:XX_BIN_DIR }).Count -ne 1) { throw 'Duplicate PATH entry.' }
    $installedHash = (Get-FileHash -LiteralPath $exe).Hash
    [IO.File]::AppendAllText($fixture, 'corrupted')
    try {
        & $installer
        throw 'Installer accepted a corrupt archive.'
    } catch {
        if ($_.Exception.Message -notmatch 'SHA-256 verification failed') { throw }
    }
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $installedHash) { throw 'Existing executable changed after verification failed.' }
    if ([Environment]::GetEnvironmentVariable('Path', 'User') -cne $userPath) { throw 'Explicit install directory modified user PATH.' }
    Write-Host 'Installer replacement, voice provisioning, rerun and checksum rejection passed.'
} finally {
    $env:Path = $oldPath
    $env:XX_BIN_DIR = $oldBin
    $env:XX_TEST_RELEASE = $oldRelease
    $env:XX_TEST_TOOLS = $oldTools
    if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
}
