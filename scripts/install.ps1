# Windows PowerShell 5.1+ or PowerShell 7. Run directly or as a downloaded script block.
& {
    $ErrorActionPreference = 'Stop'
    $version = '0.2.1'
    $repository = 'github.com/Luthiraa/xx'
    $archive = "xx-$version-windows-x86_64.zip"
    $architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($env:OS -ne 'Windows_NT' -or $architecture -ne 'AMD64') {
        throw 'This xx archive requires x64 Windows.'
    }
    $github = Get-Command gh -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (!$github) {
        throw 'Install GitHub CLI and sign in with gh auth login to access the private xx release.'
    }

    function Import-PackagePaths {
        # WinGet can add either its links directory or the unpacked FFmpeg bin directory.
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
        $links = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links'
        foreach ($directory in ("$userPath;$machinePath;$links" -split ';')) {
            $directory = [Environment]::ExpandEnvironmentVariables($directory)
            if ($directory -and ($env:Path -split ';') -notcontains $directory -and (Test-Path -LiteralPath $directory -PathType Container)) {
                $env:Path += ";$directory"
            }
        }
    }

    function Test-VoiceTools {
        (Get-Command ffmpeg.exe -CommandType Application -ErrorAction SilentlyContinue) -and
            (Get-Command ffplay.exe -CommandType Application -ErrorAction SilentlyContinue)
    }

    $bin = if ($env:XX_BIN_DIR) {
        [IO.Path]::GetFullPath($env:XX_BIN_DIR)
    } else {
        Join-Path $env:LOCALAPPDATA 'Programs\xx'
    }
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('xx-install-' + [guid]::NewGuid())
    $pending = $null
    try {
        $null = New-Item -ItemType Directory -Path $temp
        & $github.Source release download "v$version" --repo $repository --pattern $archive --pattern SHA256SUMS --dir $temp
        if ($LASTEXITCODE -ne 0) {
            throw "Could not download v$version from $repository. Check gh auth status and your repository access."
        }

        $archivePath = Join-Path $temp $archive
        $pattern = '^([0-9a-fA-F]{64}) [ *]' + [regex]::Escape($archive) + '$'
        $entries = @(Select-String -LiteralPath (Join-Path $temp 'SHA256SUMS') -Pattern $pattern -CaseSensitive)
        if ($entries.Count -ne 1 -or (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash -ne $entries[0].Matches[0].Groups[1].Value) {
            throw "SHA-256 verification failed for $archive."
        }

        $unpacked = Join-Path $temp 'release'
        Expand-Archive -LiteralPath $archivePath -DestinationPath $unpacked
        $binary = Join-Path $unpacked 'xx.exe'
        $identity = & $binary --version
        if ($LASTEXITCODE -ne 0 -or $identity -ne "xx $version") {
            throw "The verified executable could not run as xx $version. Check that Windows and its x64 Visual C++ runtime are up to date."
        }

        Import-PackagePaths
        if (!(Test-VoiceTools)) {
            $winget = Get-Command winget -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
            if (!$winget) {
                throw 'Install App Installer (WinGet), or put ffmpeg.exe and ffplay.exe on PATH, then rerun.'
            }
            & $winget.Source install --exact --id Gyan.FFmpeg --source winget --scope user --silent --accept-package-agreements --accept-source-agreements
            $result = $LASTEXITCODE
            Import-PackagePaths
            if (!(Test-VoiceTools)) {
                throw "WinGet exit code $result. The voice tools ffmpeg.exe and ffplay.exe must both be on PATH."
            }
        }

        $null = [IO.Directory]::CreateDirectory($bin)
        $destination = Join-Path $bin 'xx.exe'
        $manual = Join-Path $bin 'xx-docs'
        $null = [IO.Directory]::CreateDirectory((Join-Path $manual 'docs'))
        foreach ($name in @('README.md', 'THIRD-PARTY-NOTICES.txt', 'docs\GUIDE.md')) {
            [IO.File]::Copy((Join-Path $unpacked $name), (Join-Path $manual $name), $true)
        }
        if (!(Test-Path -LiteralPath $destination -PathType Leaf) -or
            (Get-FileHash -LiteralPath $destination).Hash -ne (Get-FileHash -LiteralPath $binary).Hash) {
            # Stage on the destination volume so replacing an existing executable is atomic.
            $pending = Join-Path $bin ('.xx-install-' + [guid]::NewGuid())
            $null = [IO.Directory]::CreateDirectory($pending)
            $staged = Join-Path $pending 'xx.exe'
            [IO.File]::Copy($binary, $staged)
            if ([IO.File]::Exists($destination)) {
                try { [IO.File]::Replace($staged, $destination, (Join-Path $pending 'previous.exe')) }
                catch { throw "Could not replace $destination. Close any running xx sessions and retry. $_" }
            } else {
                [IO.File]::Move($staged, $destination)
            }
        }

        if (!$env:XX_BIN_DIR) {
            $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
            if (($userPath -split ';') -notcontains $bin) {
                [Environment]::SetEnvironmentVariable('Path', ("$bin;$userPath").TrimEnd(';'), 'User')
            }
        }
        $remaining = @($env:Path -split ';' | Where-Object { $_ -and $_ -ne $bin })
        $env:Path = (@($bin) + $remaining) -join ';'
        Write-Host "Installed xx $version at $destination. Run xx demo to try it."
    } finally {
        if ($pending -and [IO.Directory]::Exists($pending)) { [IO.Directory]::Delete($pending, $true) }
        if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
    }
}
