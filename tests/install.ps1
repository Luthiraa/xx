# Run on a Windows host with its native release archive.
param([Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference = 'Stop'
$installer = Join-Path $PSScriptRoot '..\scripts\install.ps1'
$archiveFile = Get-Item -LiteralPath $Archive
$temp = Join-Path ([IO.Path]::GetTempPath()) ('xx-installer-test-' + [guid]::NewGuid())
$oldBin = $env:XX_BIN_DIR
$oldPath = $env:Path
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')

function Invoke-WebRequest {
    param([string]$Uri, [string]$OutFile, [switch]$UseBasicParsing)
    $name = [IO.Path]::GetFileName($Uri)
    if ($Uri -cne "https://raw.githubusercontent.com/Luthiraa/xx/dist-v0.3.1/$name") {
        throw "Unexpected download URL $Uri"
    }
    Copy-Item -LiteralPath (Join-Path $assets $name) -Destination $OutFile
}

try {
    $env:XX_BIN_DIR = Join-Path $temp 'installed xx'
    $assets = Join-Path $temp 'release'
    $null = [IO.Directory]::CreateDirectory($assets)
    $fixture = Join-Path $assets $archiveFile.Name
    Copy-Item -LiteralPath $archiveFile.FullName -Destination $fixture
    $hash = (Get-FileHash -LiteralPath $fixture).Hash
    "$hash  $($archiveFile.Name)" | Set-Content (Join-Path $assets 'SHA256SUMS') -Encoding ASCII
    $null = [IO.Directory]::CreateDirectory($env:XX_BIN_DIR)
    $exe = Join-Path $env:XX_BIN_DIR 'xx.exe'
    [IO.File]::WriteAllText($exe, 'old executable')
    & $installer
    $identity = & $exe --version
    if ($LASTEXITCODE -ne 0 -or $identity -ne 'xx 0.3.1') { throw 'Installed binary failed to start.' }
    if (!(Test-Path -LiteralPath (Join-Path $env:XX_BIN_DIR 'xx-docs\THIRD-PARTY-NOTICES.txt'))) { throw 'Notices missing.' }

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
    Write-Host 'Installer replacement, rerun and checksum rejection passed.'
} finally {
    $env:Path = $oldPath
    $env:XX_BIN_DIR = $oldBin
    if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
}
