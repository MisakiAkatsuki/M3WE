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
    Invoke-Checked cargo @('fetch','--locked','--manifest-path','../plugins/explorer/Cargo.toml','--target','x86_64-pc-windows-msvc')
    Invoke-Checked node @('../deploy/notices.mjs','--check')
    & "$PSScriptRoot/Build-Rust.ps1" -Product Explorer
    $mme=& "$PSScriptRoot/Prepare-MME.ps1"
    $priorSdk=$env:M3WE_D3DX9
    try {
        $env:M3WE_D3DX9=$mme.Sdk
        & "$PSScriptRoot/Build-Rust.ps1" -Product M3WE
    } finally { $env:M3WE_D3DX9=$priorSdk }
    $argsList=@($cli,'bundle','--ci','--bundles','nsis','--features','mme-runtime')
    # Use a distinct filename on upgrades while the previous short-lived
    # Explorer host can still have the old module mapped.
    $bundle=@{resources=$mme.Resources+@{'target/release/m3we_explorer.dll'="M3WEExplorer-$version.dll"}}
    if ($Mode -eq 'Candidate') { $bundle.createUpdaterArtifacts=$false }
    $config=@{bundle=$bundle} | ConvertTo-Json -Depth 5 -Compress
    [IO.File]::WriteAllText($override,$config,[Text.Encoding]::ASCII)
    $argsList+=@('--config',$override)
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
    $label=& node ../deploy/release.mjs label
    if ($LASTEXITCODE) {throw 'Invalid release date'}
    $dir=Join-Path $pwd 'target/release/bundle/windows'
    $null=[IO.Directory]::CreateDirectory($dir)
    $raw=Join-Path $pwd "target/release/bundle/nsis/M3WE_$($version)_x64-setup.exe"
    $setup=Join-Path $dir "M3WE_$($label)_x64-setup.exe"
    if ($Mode -eq 'Candidate' -and (Test-Path -LiteralPath "$setup.sig")) {
        throw 'A signed package already exists. Use a clean build directory for candidate builds.'
    }
    Copy-Item -LiteralPath $raw -Destination $setup
    if($Mode -eq 'Local'){Copy-Item -LiteralPath "$raw.sig" -Destination "$setup.sig"}
    $kind=if ($Mode -eq 'Candidate'){'candidate'}else{'manifest'}
    Invoke-Checked node @('../deploy/release.mjs',$kind)
    Write-Output $setup
} finally {
    Pop-Location
    if ([IO.File]::Exists($override)) { [IO.File]::Delete($override) }
    [IO.Directory]::Delete($job,$false)
}
