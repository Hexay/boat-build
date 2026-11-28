# Installs boat-build into %LOCALAPPDATA%\boat-build (or $env:BOAT_BUILD_DIR) and adds it to the user PATH:
#   [Net.ServicePointManager]::SecurityProtocol = 'Tls12'; irm https://raw.githubusercontent.com/Hexay/boat-build/main/install.ps1 | iex
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Windows PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = if ($env:BOAT_BUILD_REPO) { $env:BOAT_BUILD_REPO } else { 'Hexay/boat-build' }
$tag = if ($env:BOAT_BUILD_TAG) { $env:BOAT_BUILD_TAG } else { 'latest' }
$dir = if ($env:BOAT_BUILD_DIR) { $env:BOAT_BUILD_DIR } else { Join-Path $env:LOCALAPPDATA 'boat-build' }
# x64 PowerShell on ARM64 reports AMD64; the x64 build runs there under emulation.
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'aarch64' } else { 'x86_64' }
$asset = "boat-build-$arch-pc-windows-msvc.zip"
$base = if ($tag -eq 'latest') {
    "https://github.com/$repo/releases/latest/download"
} else {
    "https://github.com/$repo/releases/download/$tag"
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("boat-build-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $file = Join-Path $tmp $asset
    Invoke-WebRequest -Uri "$base/$asset" -OutFile $file -UseBasicParsing
    $sumsFile = Join-Path $tmp 'SHA256SUMS'
    Invoke-WebRequest -Uri "$base/SHA256SUMS" -OutFile $sumsFile -UseBasicParsing
    $line = Select-String -Path $sumsFile -SimpleMatch -Pattern $asset | Select-Object -First 1
    if (-not $line) { throw "no checksum for $asset in SHA256SUMS" }
    $expected = ($line.Line -split '\s+')[0]
    $actual = (Get-FileHash -Algorithm SHA256 -Path $file).Hash
    if ($actual.ToLower() -ne $expected.ToLower()) {
        throw "checksum mismatch for $asset (expected $expected, got $actual)"
    }
    Expand-Archive -Path $file -DestinationPath $tmp
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item -Force (Join-Path $tmp 'boat-build.exe') (Join-Path $dir 'boat-build.exe')
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($userPath -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', "$userPath;$dir", 'User')
        Write-Host "added $dir to your user PATH (open a new terminal)"
    }
    Write-Host "installed $(Join-Path $dir 'boat-build.exe')"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
