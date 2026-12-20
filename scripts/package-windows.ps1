param(
    [string]$Version,
    [string]$IsccPath,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$binary = Join-Path $root "target\$target\release\tracepulse.exe"
$output = Join-Path $root 'dist\windows'

Push-Location $root
try {
    if (-not $Version) {
        $metadata = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo metadata.' }
        $Version = ($metadata.packages | Where-Object { $_.name -eq 'tracepulse' }).version
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') {
        throw "Invalid package version: $Version"
    }
    if (-not $IsccPath) {
        $candidates = @(
            (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 7\ISCC.exe'),
            (Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe')
        )
        $IsccPath = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $IsccPath) {
            $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
            if ($command) { $IsccPath = $command.Source }
        }
    }
    if (-not $IsccPath -or -not (Test-Path -LiteralPath $IsccPath -PathType Leaf)) {
        throw 'Inno Setup 7 ISCC.exe was not found. Install it or pass -IsccPath.'
    }
    $compilerVersion = & $IsccPath --version
    if ($LASTEXITCODE -ne 0 -or $compilerVersion -notmatch '^([0-9]+)\.' -or [int]$Matches[1] -lt 7) {
        throw 'Inno Setup 7 or later is required.'
    }
    if (-not $SkipBuild) {
        cargo build --release --locked --target $target --bin tracepulse
        if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed.' }
    }
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
        throw "Release binary not found: $binary"
    }
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $portable = Join-Path $output "TracePulse-Community-Portable-v$Version-x64.zip"
    $setupName = "TracePulse-Community-Setup-v$Version-x64"
    $staging = Join-Path ([System.IO.Path]::GetTempPath()) ("tracepulse-package-" + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $staging | Out-Null
    try {
        Copy-Item -LiteralPath $binary -Destination $staging
        Copy-Item -LiteralPath (Join-Path $root 'LICENSE-APACHE') -Destination (Join-Path $staging 'LICENSE')
        Copy-Item -LiteralPath (Join-Path $root 'THIRD_PARTY_LICENSES.html') -Destination $staging
        Copy-Item -LiteralPath (Join-Path $root 'installer\windows\README-PORTABLE.txt') -Destination $staging
        Copy-Item -LiteralPath (Join-Path $root 'installer\windows\start-portable.bat') -Destination $staging
        $notices = Join-Path $root 'third-party-notices\THIRD_PARTY_NOTICES.txt'
        if (Test-Path -LiteralPath $notices) { Copy-Item -LiteralPath $notices -Destination $staging }
        Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $portable -Force
    } finally {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
    & $IsccPath "/DMyAppVersion=$Version" "/DSourceExe=$binary" "/DOutputDir=$output" `
        "/DOutputName=$setupName" (Join-Path $root 'installer\windows\tracepulse-community.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compilation failed.' }
    $setup = Join-Path $output "$setupName.exe"
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'Setup executable not found.' }
    $lines = foreach ($path in @($setup, $portable)) {
        '{0}  {1}' -f (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path -Leaf $path)
    }
    [System.IO.File]::WriteAllLines((Join-Path $output 'SHA256SUMS.txt'), [string[]]$lines, [System.Text.Encoding]::ASCII)
    Write-Host "Packages written to $output"
} finally {
    Pop-Location
}
