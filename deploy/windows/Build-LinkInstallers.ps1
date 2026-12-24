# Build the two optional Windows installers after plugins/after-effects/build.ps1.
# This script never installs into an Adobe directory. -Test uses an isolated
# fixture, a different registry entry and a non-elevated installer.
[CmdletBinding()]
param(
    [ValidateSet('M3WE','MMD','Both')][string]$Product='Both',
    [string]$MakeNsis=(Join-Path $env:LOCALAPPDATA 'tauri/NSIS/makensis.exe'),
    [switch]$Test
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$MakeNsis=(Resolve-Path -LiteralPath $MakeNsis).Path
$version=& node "$root/deploy/release.mjs" version
if($LASTEXITCODE -or $version -notmatch '^\d+\.\d+\.\d+$'){throw 'Version mismatch'}
$label=& node "$root/deploy/release.mjs" label
if($LASTEXITCODE -or $label -notmatch '^\d{8}\.\d+$'){throw 'Invalid date'}
$out=Join-Path $root 'app/target/release/bundle/after-effects'
if($Test) {
    $out=Join-Path $env:TEMP ('M3WE-link-test-'+[guid]::NewGuid().ToString('N'))
}
$null=[IO.Directory]::CreateDirectory($out)
function Invoke-Fixture([string]$program,[int]$expected=0) {
    $p=Start-Process -FilePath $program -ArgumentList '/S' -PassThru -WindowStyle Hidden -Wait
    if($p.ExitCode -ne $expected){ throw "Unexpected installer result $($p.ExitCode) in $program (expected $expected)" }
}
function Test-Payload([string[]]$names,[string]$from,[string]$to) {
    foreach ($name in $names) {
        if((Get-FileHash -LiteralPath "$from/$name").Hash -ne (Get-FileHash -LiteralPath "$to/$name").Hash){
            throw "Payload mismatch: $name"
        }
    }
}
foreach($edition in @('M3WE','MMD')) {
    if($Product -notin @('Both',$edition)){continue}
    $mmd=$edition -eq 'MMD'
    $title=if ($mmd){'MMD Importer & Exporter'}else{'M3WE Importer'}
    $source=Join-Path $root "app/target/release/AfterEffects/$title"
    $entries=@("$title.aex","$edition Importer - Render.aex")
    if($mmd){$entries+='MMDFileHost.exe'}
    foreach ($file in $entries) {
        $path=Join-Path $source $file
        if(!(Test-Path -LiteralPath $path -PathType Leaf)){throw "Build the $edition plug-ins first: $file"}
        if ($file.EndsWith('.aex') -and [Diagnostics.FileVersionInfo]::GetVersionInfo($path).ProductVersion -ne $label) {
            throw "Rebuild $file for $label"
        }
    }
    if($mmd){Test-Payload @('MMDFileHost.exe') "$root/app/target/release" $source}
    $setup=Join-Path $out "$($edition)Link_${label}_x64-setup.exe"
    $guide=Join-Path $root "plugins/after-effects/$($edition.ToLowerInvariant())-link/README.md"
    $opts=@('/INPUTCHARSET','UTF8','/V2',"/DVERSION=$version","/DLABEL=$label","/DOUTFILE=$setup",
            "/DEDITION=$edition","/DPAYLOAD=$source","/DSOURCE=$root","/DGUIDE=$guide")
    if ($mmd){$opts+='/DMMD'}
    if ($Test) {
        $reg="HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\studio.m3we.link.$edition.26.0.isolated"
        if(Test-Path -LiteralPath $reg){throw 'An isolated test is already registered.'}
        $stage=Join-Path $out "Test $edition"
        $folder=Join-Path $stage "Plug-ins/$title"
        $null=[IO.Directory]::CreateDirectory("$stage/Plug-ins")
        $opts+="/DTRIAL=$stage"
    }
    & $MakeNsis @opts "$PSScriptRoot/AfterEffects.nsi"
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $setup)){throw "Installer build failed for $edition"}
    if (!$Test) {
        if (!$mmd -and (Test-Path -LiteralPath "$source/ImporterM3WE.prm")) {
            if([Diagnostics.FileVersionInfo]::GetVersionInfo("$source/ImporterM3WE.prm").ProductVersion -ne $label){
                throw 'Rebuild the optional MediaCore importer for this release.'
            }
            # Optional MediaCore importer is never installed globally by either setup.
            Copy-Item -LiteralPath "$source/ImporterM3WE.prm" -Destination $out
            Test-Payload @('ImporterM3WE.prm') $source $out
        }
        Write-Output $setup
        continue
    }
    Invoke-Fixture $setup
    Test-Payload $entries $source $folder
    if((Get-Item -LiteralPath $reg).GetValue('DisplayVersion') -ne $label){throw 'Missing entry'}
    if(Test-Path -LiteralPath "$folder/ImporterM3WE.prm"){throw 'Unexpected shared plug-in'}
    if(!$mmd -and (Test-Path -LiteralPath "$folder/MMDFileHost.exe")){throw 'Unexpected worker'}
    # Simulate a loaded effect. Reject the upgrade before replacing the first file.
    $lease=[IO.File]::Open("$folder/$($entries[1])",'Open','Read','Read')
    try {Invoke-Fixture $setup 32} finally {$lease.Dispose()}
    Test-Payload $entries $source $folder
    $note=Join-Path $folder 'user-note.txt'
    [IO.File]::WriteAllText($note,'kept')
    [IO.File]::WriteAllText("$folder/$($entries[0])",'previous plug-in')
    Invoke-Fixture $setup
    Test-Payload $entries $source $folder
    Invoke-Fixture "$folder/Uninstall.exe"
    if ((Test-Path -LiteralPath $reg) -or [IO.File]::ReadAllText($note) -cne 'kept'){throw 'Removal damaged other files'}
    foreach ($name in $entries){if(Test-Path -LiteralPath "$folder/$name"){throw "Still installed: $name"}}
    Invoke-Fixture $setup 80
    Write-Output "$edition isolated install, locked-file refusal, upgrade, removal and foreign folder protection passed."
}
