# Create a private, offline update directory. This script never uploads files.
#Requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$WindowsDirectory,
    [Parameter(Mandatory)][string]$MacArchive,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$MacSha256,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Python = 'py'
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$release = Join-Path $root 'deploy/release.mjs'
$windows = (Resolve-Path -LiteralPath $WindowsDirectory).Path
$mac = (Resolve-Path -LiteralPath $MacArchive).Path
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $dest) { throw 'Choose a new output directory.' }
if ($env:TAURI_SIGNING_PRIVATE_KEY -or $env:TAURI_SIGNING_PRIVATE_KEY_PATH -or $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
    throw 'This command accepts only the local Windows key store.'
}
$version = & node $release version
if ($LASTEXITCODE) { throw 'Version mismatch' }
$label = & node $release label
if ($LASTEXITCODE) { throw 'Invalid release date' }
$macName = "M3WE_$($label)_aarch64.app.tar.gz"
$winName = "M3WE_$($label)_x64-setup.exe"
if ([IO.Path]::GetFileName($mac) -cne $macName) { throw 'Wrong Mac update name or version.' }
& node $release verify $windows
if ($LASTEXITCODE) { throw 'Windows update verification failed.' }
$staging = Join-Path (Split-Path -Parent $dest) ("M3WE-updates-" + [guid]::NewGuid().ToString('N'))
$packages = Join-Path $staging "v$label"
$null = [IO.Directory]::CreateDirectory($packages)
$archive = Join-Path $packages $macName
try {
    foreach ($name in @($winName, "$winName.sig")) {
        [IO.File]::Copy((Join-Path $windows $name), (Join-Path $packages $name))
    }
    [IO.File]::Copy($mac, $archive)
    $lock = [IO.File]::OpenRead($archive)
    try {
        # Inspect the exact bytes we will sign. No writable handles or renames.
        & $Python (Join-Path $root 'app/scripts/package-update-macos.py') --inspect $archive --sha256 $MacSha256
        if ($LASTEXITCODE) { throw 'Mac update verification failed.' }
        $keyFile = Join-Path $env:LOCALAPPDATA 'M3WE-Release/updater.key.dpapi'
        $pub = (Get-Content -Raw -LiteralPath (Join-Path $root 'app/tauri.macos.conf.json') | ConvertFrom-Json).plugins.updater.pubkey
        if ($pub -cne [IO.File]::ReadAllText("$keyFile.pub").Trim()) { throw 'Signing key mismatch.' }
        $cli = (Resolve-Path -LiteralPath (Join-Path $root 'app/node_modules/@tauri-apps/cli/tauri.js')).Path
        $key = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyFile),$null,[Security.Cryptography.DataProtectionScope]::CurrentUser)
        try {
            $env:TAURI_SIGNING_PRIVATE_KEY = [Text.Encoding]::UTF8.GetString($key)
            $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
            $null = & node $cli signer sign --app-version $version $archive
            if ($LASTEXITCODE) { throw 'Could not prepare the Mac update proof.' }
        } finally {
            [Array]::Clear($key,0,$key.Length)
            Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY,Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
        }
        & node $release stage $staging
        if ($LASTEXITCODE) { throw 'The update feed did not pass verification.' }
    } finally {
        $lock.Dispose()
    }
    [IO.Directory]::Move($staging, $dest)
    Write-Output $dest
} finally {
    # Only remove our own known temporary outputs after an interrupted attempt.
    if ([IO.Directory]::Exists($staging)) {
        foreach ($name in @($winName, "$winName.sig", $macName, "$macName.sig")) {
            [IO.File]::Delete((Join-Path $packages $name))
        }
        foreach ($name in @('latest.json', 'SHA256SUMS')) {
            [IO.File]::Delete((Join-Path $staging $name))
        }
        [IO.Directory]::Delete($packages, $false)
        [IO.Directory]::Delete($staging, $false)
    }
}
