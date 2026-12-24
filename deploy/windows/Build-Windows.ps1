# Build in a clean checkout. Candidate builds have no access to signing keys.
[CmdletBinding()]
param([ValidateSet('Candidate','Local')][string]$Mode='Candidate')
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$job=Join-Path $env:TEMP ('M3WE-package-'+[guid]::NewGuid().ToString('N'))
$null=[IO.Directory]::CreateDirectory($job)
$override=Join-Path $job 'candidate.json'
function Invoke-Checked([string]$program,[string[]]$arguments) {
    & $program @arguments
    if ($LASTEXITCODE) { throw "$program failed ($LASTEXITCODE)" }
}
Push-Location -LiteralPath (Join-Path $root 'app')
try {
    if ($env:TAURI_SIGNING_PRIVATE_KEY -or $env:TAURI_SIGNING_PRIVATE_KEY_PATH) {
        throw 'Keep signing credentials out of build jobs. Use the separate signing step.'
    }
    $cli='node_modules/@tauri-apps/cli/tauri.js'
    $version=& node ../deploy/release.mjs version
    if ($LASTEXITCODE) { throw 'Version mismatch' }
    Invoke-Checked cargo @('fetch','--locked','--target','x86_64-pc-windows-msvc')
    Invoke-Checked node @('../deploy/notices.mjs','--check')
    Invoke-Checked node @($cli,'build','--ci','--no-bundle','--','--locked')
    $argsList=@($cli,'bundle','--ci','--bundles','nsis')
    if ($Mode -eq 'Candidate') {
        [IO.File]::WriteAllText($override,'{"bundle":{"createUpdaterArtifacts":false}}',[Text.Encoding]::ASCII)
        $argsList+=@('--config',$override)
    }
    try {
        if ($Mode -eq 'Local') {
            $keyPath=Join-Path $env:LOCALAPPDATA 'M3WE-Release/updater.key.dpapi'
            $key=(Get-Content -Raw -LiteralPath 'tauri.windows.conf.json' | ConvertFrom-Json).plugins.updater.pubkey
            if ($key -cne [IO.File]::ReadAllText("$keyPath.pub").Trim()) { throw 'Signing key mismatch' }
            $raw=[Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyPath),$null,[Security.Cryptography.DataProtectionScope]::CurrentUser)
            $env:TAURI_SIGNING_PRIVATE_KEY=[Text.Encoding]::UTF8.GetString($raw)
            $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD=''
        }
        Invoke-Checked node $argsList
    } finally {
        if ($raw) { [Array]::Clear($raw,0,$raw.Length) }
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }
    $kind=if ($Mode -eq 'Candidate'){'candidate'}else{'manifest'}
    Invoke-Checked node @('../deploy/release.mjs',$kind)
    $dir=(Resolve-Path -LiteralPath 'target/release/bundle/nsis').Path
    Write-Output (Join-Path $dir "M3WE_$($version)_x64-setup.exe")
} finally {
    Pop-Location
    if ([IO.File]::Exists($override)) { [IO.File]::Delete($override) }
    [IO.Directory]::Delete($job,$false)
}
