# Install on a fresh GitHub-hosted runner only. Never operate on an existing installation.
[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Use a clean GitHub-hosted Windows runner.'
}
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$version=(Get-Content -Raw -LiteralPath "$root/app/tauri.conf.json" | ConvertFrom-Json).version
$label=& node "$root/deploy/release.mjs" label
if ($LASTEXITCODE) {throw 'Invalid release date'}
$installer=Join-Path $root "app/target/release/bundle/windows/M3WE_$($label)_x64-setup.exe"
$appPath='HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\M3WE.exe'
$assoc='HKCU:\Software\Classes\.m3we'
$remove='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\M3WE'
$work=Join-Path $env:RUNNER_TEMP ('M3WE-ci-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $work 'Windows'
$exe=Join-Path $install 'M3WE.exe'
$scene=Join-Path $work 'プロジェクト 1.m3we'
$copy=Join-Path $work 'project 2.m3we'
$previewList='HKCU:\Software\Microsoft\Windows\CurrentVersion\PreviewHandlers'
$thumbnailId='{EA1D4CFD-9659-4E2A-82D7-2C8838166013}'
$previewId='{3E535A86-4FA1-473F-84C5-DC8CE3E63477}'
$thumbnailKey="HKCU:\Software\Classes\CLSID\$thumbnailId"
$previewKey="HKCU:\Software\Classes\CLSID\$previewId"
$shellDll=Join-Path $install "M3WEExplorer-$version.dll"
function Confirm-Explorer {
    $ext='HKCU:\Software\Classes\M3WE.Project\ShellEx'
    if ((Get-Item -LiteralPath "$ext\{E357FCCD-A995-4576-B01F-234630154E96}").GetValue('') -ne $thumbnailId -or
        (Get-Item -LiteralPath "$ext\{8895B1C6-B41F-4C1C-A562-0D564250836F}").GetValue('') -ne $previewId -or
        (Get-Item -LiteralPath $previewList).GetValue($previewId) -ne 'M3WE Preview') {throw 'Missing Explorer handlers'}
    foreach ($key in @($thumbnailKey,$previewKey)) {
        if ((Get-Item -LiteralPath "$key\InprocServer32").GetValue('') -ine $shellDll) {throw 'Incorrect Explorer server path'}
        # Activate the installed class on the disposable runner only.
        $id=Split-Path -Leaf $key
        $activate="[void][Activator]::CreateInstance([type]::GetTypeFromCLSID([guid]'$id',`$true))"
        & pwsh -NoProfile -NonInteractive -STA -Command $activate
        if ($LASTEXITCODE) {throw "Could not load Explorer handler $id"}
    }
    if ((Get-FileHash -LiteralPath $shellDll).Hash -ne (Get-FileHash -LiteralPath "$root/app/target/release/m3we_explorer.dll").Hash) {throw 'Incorrect Explorer module'}
}
foreach ($key in @($install,$appPath,$assoc,$remove,$thumbnailKey,$previewKey)) {
    if (Test-Path -LiteralPath $key) { throw "Existing installation or file association: $key" }
}
function Invoke-Package([string]$file,[string[]]$arguments){
    $p=Start-Process -FilePath $file -ArgumentList $arguments -WindowStyle Hidden -PassThru -Wait
    if ($p.ExitCode) {throw "Failed: $file ($($p.ExitCode))"}
}
$null=[IO.Directory]::CreateDirectory($work)
Invoke-Package $installer @('/S','/NS',"/D=$install")
& "$PSScriptRoot/Prepare-MME.ps1" -VerifyDirectory $install
Confirm-Explorer
if ((Get-Item -LiteralPath $appPath).GetValue('') -ine $exe) { throw 'Incorrect App Paths entry' }
if ((Get-Item -LiteralPath $assoc).GetValue('') -ne 'M3WE.Project') {throw 'Incorrect association'}
if ((Get-Item -LiteralPath $remove).GetValue('DisplayVersion') -ne $version) {throw 'Incorrect product version'}
foreach ($doc in @('LICENSE','THIRD_PARTY_NOTICES.txt')){
    if ((Get-FileHash -LiteralPath "$root/$doc").Hash -ne (Get-FileHash -LiteralPath "$install/$doc").Hash) {throw "Missing notice $doc"}
}
Invoke-Package $exe @('--blank',('"{0}"' -f $scene))
$original=(Get-FileHash -LiteralPath $scene).Hash
# An in-place upgrade must not remember itself as the previous application.
Invoke-Package $installer @('/S','/NS','/UPDATE',"/D=$install")
& "$PSScriptRoot/Prepare-MME.ps1" -VerifyDirectory $install
Confirm-Explorer
$command=(Get-Item -LiteralPath 'HKCU:\Software\Classes\M3WE.Project\shell\open\command').GetValue('')
if ($command -ine ('"'+$exe+'" "%1"')) {throw 'Incorrect association command after update'}
Invoke-Package $exe @('--inspect',('"{0}"' -f $scene))
Invoke-Package $exe @('--save-as',('"{0}"' -f $scene),('"{0}"' -f $copy))
Invoke-Package $exe @('--inspect',('"{0}"' -f $copy))
Invoke-Package "$install/uninstall.exe" @('/S',"_?=$install")
if ((Get-FileHash -LiteralPath $scene).Hash -ne $original -or !(Test-Path -LiteralPath $copy)) {throw 'Project not preserved'}
if ((Test-Path -LiteralPath $previewList) -and (Get-Item -LiteralPath $previewList).GetValue($previewId)) {throw 'Orphaned preview handler'}
foreach ($key in @($exe,$appPath,$remove,$assoc,$shellDll,$thumbnailKey,$previewKey,'HKCU:\Software\Classes\M3WE.Project')){
    if (Test-Path -LiteralPath $key) {throw "Uninstall left $key"}
}
# Reinstall with a pre-existing association on this disposable runner.
$null=New-Item -Path $assoc -Value 'Existing.Editor'
try {
    Invoke-Package $installer @('/S','/NS',"/D=$install")
    if ((Get-Item -LiteralPath $assoc).GetValue('') -ne 'Existing.Editor') {throw 'Existing default changed'}
    Invoke-Package "$install/uninstall.exe" @('/S',"_?=$install")
    if ((Get-Item -LiteralPath $assoc).GetValue('') -ne 'Existing.Editor') {throw 'Existing association removed'}
} finally {
    $k=Get-Item -LiteralPath $assoc -ErrorAction SilentlyContinue
    if ($k -and $k.GetValue('') -eq 'Existing.Editor' -and $k.SubKeyCount -eq 0 -and $k.ValueCount -eq 1) {
        Remove-Item -LiteralPath $assoc
    }
}
Write-Output 'Install, upgrade, association ownership, save, inspection and removal passed.'
