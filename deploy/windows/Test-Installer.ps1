# Install on a fresh GitHub-hosted runner only. Never operate on an existing installation.
[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Use a clean GitHub-hosted Windows runner.'
}
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$version=(Get-Content -Raw -LiteralPath "$root/app/tauri.conf.json" | ConvertFrom-Json).version
$installer=Join-Path $root "app/target/release/bundle/nsis/M3WE_$($version)_x64-setup.exe"
$appPath='HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\M3WE.exe'
$assoc='HKCU:\Software\Classes\.m3we'
$remove='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\M3WE'
$work=Join-Path $env:RUNNER_TEMP ('M3WE-ci-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $work 'Windows'
$exe=Join-Path $install 'M3WE.exe'
$scene=Join-Path $work 'プロジェクト 1.m3we'
$copy=Join-Path $work 'project 2.m3we'
foreach ($key in @($install,$appPath,$assoc,$remove)) {
    if (Test-Path -LiteralPath $key) { throw "Existing installation or file association: $key" }
}
function Invoke-Package([string]$file,[string[]]$arguments){
    $p=Start-Process -FilePath $file -ArgumentList $arguments -WindowStyle Hidden -PassThru -Wait
    if ($p.ExitCode) {throw "Failed: $file ($($p.ExitCode))"}
}
$null=[IO.Directory]::CreateDirectory($work)
Invoke-Package $installer @('/S','/NS',"/D=$install")
if ((Get-Item -LiteralPath $appPath).GetValue('') -ine $exe) { throw 'Incorrect App Paths entry' }
if ((Get-Item -LiteralPath $assoc).GetValue('') -ne 'M3WE.Project') {throw 'Incorrect association'}
if ((Get-Item -LiteralPath $remove).GetValue('DisplayVersion') -ne $version) {throw 'Incorrect product version'}
foreach ($doc in @('LICENSE','THIRD_PARTY_NOTICES.txt')){
    if ((Get-FileHash -LiteralPath "$root/$doc").Hash -ne (Get-FileHash -LiteralPath "$install/$doc").Hash) {throw "Missing notice $doc"}
}
Invoke-Package $exe @('--blank',('"{0}"' -f $scene))
$original=(Get-FileHash -LiteralPath $scene).Hash
Invoke-Package $exe @('--inspect',('"{0}"' -f $scene))
Invoke-Package $exe @('--save-as',('"{0}"' -f $scene),('"{0}"' -f $copy))
Invoke-Package $exe @('--inspect',('"{0}"' -f $copy))
Invoke-Package "$install/uninstall.exe" @('/S',"_?=$install")
if ((Get-FileHash -LiteralPath $scene).Hash -ne $original -or !(Test-Path -LiteralPath $copy)) {throw 'Project not preserved'}
foreach ($key in @($exe,$appPath,$remove)){
    if (Test-Path -LiteralPath $key) {throw "Uninstall left $key"}
}
if ((Test-Path -LiteralPath $assoc) -and (Get-Item -LiteralPath $assoc).GetValue('') -eq 'M3WE.Project') {throw 'Association still points to uninstalled copy'}
Write-Output 'Installation, registration, project save, inspection and removal passed.'
