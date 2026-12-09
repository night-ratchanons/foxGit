# Install or update FoxLayers on Windows 10/11 with one command (PowerShell, no admin needed):
#
#   irm https://github.com/<owner>/<repo>/releases/latest/download/install.ps1 | iex
#
# Downloads the Setup .exe of the latest release, checks it against SHA256SUMS.txt and installs
# it silently for the current user (%LOCALAPPDATA%\Programs\FoxLayers, Start menu entry, uninstall
# from Settings > Apps).
#
# Options (set before running):
#   $env:FOXGIT_VERSION = "0.2.0"     install this version instead of the latest release
#   $env:FOXGIT_DOWNLOAD_URL = "https://..."    take the files from a mirror (a folder with the release files)
#   $env:FOXGIT_NO_LAUNCH = "1"       don't open FoxLayers afterwards

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Invoke-WebRequest is very slow with a progress bar
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # The release workflow fills this in; FOXGIT_REPO=owner/name overrides it.
    $repo = if ($env:FOXGIT_REPO) { $env:FOXGIT_REPO } else { '__FOXGIT_REPO__' }

    if ($env:FOXGIT_DOWNLOAD_URL) {
        if (-not $env:FOXGIT_VERSION) { throw 'Set FOXGIT_VERSION when using FOXGIT_DOWNLOAD_URL' }
        $version = $env:FOXGIT_VERSION.TrimStart('v')
        $base = $env:FOXGIT_DOWNLOAD_URL.TrimEnd('/')
    } else {
        if ($repo -notmatch '^[^/]+/[^/]+$') { throw 'Set FOXGIT_REPO=owner/name' }
        if ($env:FOXGIT_VERSION) {
            $tag = 'v' + $env:FOXGIT_VERSION.TrimStart('v')
        } else {
            $latest = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" `
                -Headers @{ 'User-Agent' = 'FoxLayers-installer' }
            $tag = $latest.tag_name
            if (-not $tag) { throw "No published release found in $repo" }
        }
        $version = $tag.TrimStart('v')
        $base = "https://github.com/$repo/releases/download/$tag"
    }

    if (-not [Environment]::Is64BitOperatingSystem) { throw 'FoxLayers needs 64-bit Windows' }

    $file = "FoxLayers-$version-windows-x64-setup.exe"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('foxlayers-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $exe = Join-Path $tmp $file
        $sums = Join-Path $tmp 'SHA256SUMS.txt'
        Write-Host "Downloading $file"
        Invoke-WebRequest "$base/$file" -OutFile $exe -UseBasicParsing
        Invoke-WebRequest "$base/SHA256SUMS.txt" -OutFile $sums -UseBasicParsing

        $want = $null
        foreach ($line in Get-Content $sums) {
            $parts = $line.Trim() -split '\s+', 2
            if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $file) { $want = $parts[0]; break }
        }
        if (-not $want) { throw "$file is not listed in SHA256SUMS.txt" }
        $got = (Get-FileHash $exe -Algorithm SHA256).Hash
        if ($got -ne $want) { throw "Checksum mismatch for $file - not installing it" }

        Write-Host "Installing FoxLayers $version"
        $p = Start-Process $exe -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER' `
            -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "Setup failed (exit code $($p.ExitCode))" }
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    $app = Join-Path $env:LOCALAPPDATA 'Programs\FoxLayers\FoxLayers.exe'
    Write-Host "FoxLayers $version installed. Find it in the Start menu."
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
        Write-Host 'FoxLayers needs Git: winget install --id Git.Git -e   (or https://git-scm.com/downloads)'
    }
    if (-not $env:FOXGIT_NO_LAUNCH -and (Test-Path $app) -and -not (Get-Process foxlayers -ErrorAction SilentlyContinue)) {
        Start-Process $app
    }
}
