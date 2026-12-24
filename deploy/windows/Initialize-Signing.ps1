# Run once from a trusted checkout. Never output an unprotected key.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'This key store requires Windows.' }
$root = Join-Path $env:LOCALAPPDATA 'M3WE-Release'
$target = Join-Path $root 'updater.key.dpapi'
if (Test-Path -LiteralPath $target) { throw 'An update key already exists. No changes made.' }
$cli = (Resolve-Path -LiteralPath "$PSScriptRoot/../../app/node_modules/@tauri-apps/cli/tauri.js").Path
$null = [IO.Directory]::CreateDirectory($root)
$scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
try {
    # No key files, passwords, console output or command-line secrets.
    $generated = & node $cli signer generate --ci 2>&1
    if ($LASTEXITCODE) { throw 'Could not generate a signing key.' }
    $keys = [regex]::Matches(($generated -join "`n"),'[A-Za-z0-9+/]{96,}={0,2}')
    foreach ($value in $keys) {
        $decoded = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($value.Value))
        if ($decoded -match '(?i)^untrusted comment:.*(?:secret|private) key') { $secret = $value.Value }
        elseif ($decoded -match '(?i)^untrusted comment:.*public key') { $public = $value.Value }
    }
    if (!$public -or !$secret -or $public -eq $secret) { throw 'Unexpected signer output. No key stored.' }
    $plain = [Text.Encoding]::UTF8.GetBytes($secret)
    $blob = [Security.Cryptography.ProtectedData]::Protect($plain,$null,$scope)
    $copy = [Security.Cryptography.ProtectedData]::Unprotect($blob,$null,$scope)
    if ([Text.Encoding]::UTF8.GetString($copy) -cne $secret) { throw 'Key protection failed.' }
    $file = [IO.File]::Open($target,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $file.Write($blob,0,$blob.Length); $file.Flush($true) } finally { $file.Dispose() }
    [IO.File]::WriteAllText("$target.pub",$public,[Text.Encoding]::ASCII)
    Write-Output "Encrypted for the current Windows user: $target"
    Write-Output "Public key: $target.pub"
} finally {
    foreach ($buf in @($plain,$copy)) { if ($buf) { [Array]::Clear($buf,0,$buf.Length) } }
    Remove-Variable secret,generated,decoded,keys,value -ErrorAction SilentlyContinue
}
