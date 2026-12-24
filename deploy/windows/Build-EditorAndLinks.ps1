# Run after building the editor and both Link installers for the same version.
[CmdletBinding()]
param(
    [string]$MakeNsis=(Join-Path $env:LOCALAPPDATA 'tauri/NSIS/makensis.exe'),
    [string]$Destination,
    [string]$Links
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$bundle=Join-Path $root 'app\target\release\bundle'
if (!$Destination) {$Destination="$bundle/full"}
if (!$Links) {$Links="$bundle/after-effects"}
$version=& node "$root/deploy/release.mjs" version
if ($LASTEXITCODE) {throw 'Version mismatch'}
$label=& node "$root/deploy/release.mjs" label
if ($LASTEXITCODE) {throw 'Invalid release date'}

function Confirm-Package([string]$dir,[string]$name) {
    $file=Join-Path $dir $name
    $hash=(Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    if ("$hash  $name" -cnotin (Get-Content -LiteralPath "$dir/SHA256SUMS")) {throw "Checksum mismatch: $name"}
    & node "$root/deploy/check-payload.mjs" $file
    if ($LASTEXITCODE) {throw "Invalid installer: $name"}
}
$editor="M3WE_$($label)_x64-setup.exe"
$mmd="MMDLink_$($label)_x64-setup.exe"
Confirm-Package "$bundle/windows" $editor
Confirm-Package $Links "M3WELink_$($label)_x64-setup.exe"
Confirm-Package $Links $mmd
$null=[IO.Directory]::CreateDirectory($Destination)
$Links=(Resolve-Path -LiteralPath $Links).Path
$Destination=(Resolve-Path -LiteralPath $Destination).Path
$full="M3WE_$($label)_x64-full-setup.exe"
foreach ($file in @($full,$mmd,'SHA256SUMS')) {
    if (Test-Path -LiteralPath "$Destination/$file") {throw "Use a fresh output directory: $file"}
}
$opts=@('/INPUTCHARSET','UTF8','/V2',"/DVERSION=$version","/DLABEL=$label","/DICON=$root\app\assets\M3WE.ico",
    "/DEDITOR=$bundle\windows\$editor","/DLINKS=$Links","/DOUTFILE=$Destination\$full")
& $MakeNsis @opts "$PSScriptRoot\EditorAndLinks.nsi"
if ($LASTEXITCODE) {throw 'Could not bundle the installers'}
& node "$root/deploy/check-payload.mjs" "$Destination/$full"
if ($LASTEXITCODE) {throw 'Invalid full installer'}
Copy-Item -LiteralPath "$Links/$mmd" -Destination $Destination
$lines=foreach ($file in @($full,$mmd)) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath "$Destination/$file").Hash.ToLowerInvariant()+'  '+$file
}
[IO.File]::WriteAllLines("$Destination/SHA256SUMS",[string[]]$lines,[Text.Encoding]::ASCII)
$lines
