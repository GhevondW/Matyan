# Installs matyan.exe from a GitHub release, on Windows. In PowerShell:
#
#   irm https://raw.githubusercontent.com/GhevondW/Matyan/main/install.ps1 | iex
#
# It downloads the Windows archive, checks it against the release's SHA256SUMS, and copies
# matyan.exe into a directory you own (no administrator rights). Settings, all optional:
#
#   MATYAN_VERSION      the version to install, such as 0.1.0 (default: the latest release)
#   MATYAN_INSTALL_DIR  where to put matyan.exe (default: ~\.local\bin)
#   MATYAN_TARGET       the target triple (default: x86_64-pc-windows-msvc)
#   MATYAN_BASE_URL     the releases URL (default: https://github.com/GhevondW/Matyan/releases);
#                       a file:// URL with the same layout works for testing
#
# On Linux and macOS, use install.sh.

function Install-Matyan {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # the progress bar makes downloads slow

    function Say([string]$Message) { Write-Host "matyan-install: $Message" }
    function Fail([string]$Message) { throw "matyan-install: error: $Message" }

    # Downloads $Url to the file $OutFile; file:// URLs are copied.
    function Get-MatyanFile([string]$Url, [string]$OutFile) {
        try {
            $uri = [Uri]$Url
            if ($uri.IsFile) {
                Copy-Item -LiteralPath $uri.LocalPath -Destination $OutFile
            } else {
                Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing
            }
        } catch {
            Fail "could not download ${Url}: $($_.Exception.Message)"
        }
    }

    # Windows PowerShell 5.1 on older .NET does not offer TLS 1.2 by default.
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {}

    $base = $env:MATYAN_BASE_URL
    if (-not $base) { $base = 'https://github.com/GhevondW/Matyan/releases' }
    $base = $base.TrimEnd('/')
    $dir = $env:MATYAN_INSTALL_DIR
    if (-not $dir) { $dir = Join-Path (Join-Path $HOME '.local') 'bin' }

    $target = $env:MATYAN_TARGET
    if (-not $target) {
        if ((Test-Path variable:IsWindows) -and -not $IsWindows) {
            Fail 'this installer is for Windows; on Linux and macOS, use install.sh (see the README)'
        }
        $arch = $env:PROCESSOR_ARCHITEW6432
        if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
        switch ($arch) {
            'AMD64' { $target = 'x86_64-pc-windows-msvc' }
            'ARM64' {
                # Windows 11 on Arm runs x86_64 programs under emulation.
                Say 'no native Arm64 build yet: installing the x86_64 build, which Windows 11 runs under emulation'
                $target = 'x86_64-pc-windows-msvc'
            }
            default { Fail "no release binary for the CPU $arch; build it from source (see the README)" }
        }
    }

    $version = $env:MATYAN_VERSION
    if ($version) { $version = $version.TrimStart('v') }
    if ($version) { $url = "$base/download/v$version" } else { $url = "$base/latest/download" }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("matyan-install-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Say "downloading SHA256SUMS from $url"
        $sums = Join-Path $tmp 'SHA256SUMS'
        Get-MatyanFile "$url/SHA256SUMS" $sums
        # A line is "<sha256>  <file>"; the file names carry the version, so the latest
        # release's SHA256SUMS also tells which version it is.
        $pattern = '^([0-9a-f]{64})  (matyan-[0-9A-Za-z.+-]+-' + [regex]::Escape($target) + ')\.zip$'
        $match = Get-Content -LiteralPath $sums |
            ForEach-Object { [regex]::Match($_, $pattern) } |
            Where-Object { $_.Success } |
            Select-Object -First 1
        if (-not $match) { Fail "no archive for $target in $url/SHA256SUMS" }
        $expected = $match.Groups[1].Value
        $name = $match.Groups[2].Value
        $archive = "$name.zip"
        if ($version -and $name -ne "matyan-$version-$target") {
            Fail "SHA256SUMS lists $archive, expected matyan-$version-$target.zip"
        }

        Say "downloading $archive"
        $zip = Join-Path $tmp $archive
        Get-MatyanFile "$url/$archive" $zip
        $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { Fail "checksum mismatch for ${archive}: expected $expected, got $actual" }
        Say "checksum verified (sha256 $actual)"

        $unpacked = Join-Path $tmp 'unpacked'
        Expand-Archive -LiteralPath $zip -DestinationPath $unpacked -Force
        $exe = Join-Path (Join-Path $unpacked $name) 'matyan.exe'
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { Fail "$archive has no $name/matyan.exe" }

        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $dest = Join-Path $dir 'matyan.exe'
        # A running matyan.exe cannot be overwritten, but it can be renamed out of the way.
        $old = "$dest.old"
        Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $dest) { Move-Item -LiteralPath $dest -Destination $old -Force }
        Copy-Item -LiteralPath $exe -Destination $dest
        Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue

        $installed = & $dest --version
        if ($LASTEXITCODE -ne 0) { Fail "installed $dest, but it does not run" }
        Say "installed $installed to $dest"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    $sep = [IO.Path]::PathSeparator
    $paths = @($env:PATH -split $sep) + @("$([Environment]::GetEnvironmentVariable('Path', 'User'))" -split $sep)
    $onPath = $paths | Where-Object { $_ -and ($_.TrimEnd('\', '/') -ieq $dir.TrimEnd('\', '/')) }
    if (-not $onPath) {
        Say "$dir is not on your PATH; to add it for your user, run:"
        Say "  [Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path', 'User') + ';$dir', 'User')"
        Say 'then open a new terminal.'
    }
}

Install-Matyan
