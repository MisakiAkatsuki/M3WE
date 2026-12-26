# Build the two optional Windows installers after plugins/after-effects/build.ps1.
# This script never installs into an Adobe directory. -Test uses an isolated
# fixture, a different registry entry and a non-elevated installer.
[CmdletBinding()]
param(
    [ValidateSet('M3WE','MMD','Both')][string]$Product='Both',
    [string]$MakeNsis=(Join-Path $env:LOCALAPPDATA 'tauri/NSIS/makensis.exe'),
    [string]$PayloadRoot,
    [string]$Destination,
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
if ($Destination) {$out=[IO.Path]::GetFullPath($Destination)}
if (!$PayloadRoot) {$PayloadRoot=Join-Path $root 'app/target/release/AfterEffects'}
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
$built=@()
foreach($edition in @('M3WE','MMD')) {
    if($Product -notin @('Both',$edition)){continue}
    $mmd=$edition -eq 'MMD'
    $title=if ($mmd){'MMD Importer & Exporter'}else{'M3WE Importer'}
    $source=Join-Path $PayloadRoot $title
    $entries=@("$title.aex","$edition Importer - Render.aex")
    if($mmd){$entries+='MMDFileHost.exe'}
    foreach ($file in $entries) {
        $path=Join-Path $source $file
        if(!(Test-Path -LiteralPath $path -PathType Leaf)){throw "Build the $edition plug-ins first: $file"}
        & node "$root/deploy/check-payload.mjs" $path
        if ($LASTEXITCODE) {throw "Check the binary before packaging: $file"}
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
        $reg="HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\studio.m3we.link.$edition.MediaCore.isolated"
        if(Test-Path -LiteralPath $reg){throw 'An isolated test is already registered.'}
        $stage=Join-Path $out "Test $edition"
        $shared=Join-Path $stage 'Adobe/Common/Plug-ins/7.0/MediaCore'
        $folder=Join-Path $shared $title
        $local=Join-Path $stage 'Host/Plug-ins'
        $null=[IO.Directory]::CreateDirectory($local)
        $opts+="/DTRIAL=$stage"
    }
    & $MakeNsis @opts "$PSScriptRoot/AfterEffects.nsi"
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $setup)){throw "Installer build failed for $edition"}
    if (!$Test) {
        & node "$root/deploy/check-payload.mjs" $setup
        if ($LASTEXITCODE) {throw "Check the installer before distribution"}
        if (!$mmd -and (Test-Path -LiteralPath "$source/ImporterM3WE.prm")) {
            if([Diagnostics.FileVersionInfo]::GetVersionInfo("$source/ImporterM3WE.prm").ProductVersion -ne $label){
                throw 'Rebuild the optional MediaCore importer for this release.'
            }
            & node "$root/deploy/check-payload.mjs" "$source/ImporterM3WE.prm"
            if ($LASTEXITCODE) {throw 'Check the optional importer before distribution'}
            # Optional MediaCore importer is never installed globally by either setup.
            Copy-Item -LiteralPath "$source/ImporterM3WE.prm" -Destination $out
            Test-Payload @('ImporterM3WE.prm') $source $out
            $built+='ImporterM3WE.prm'
        }
        $built+=[IO.Path]::GetFileName($setup)
        Write-Output $setup
        continue
    }
    # Refuse an existing per-version copy before any files are written.
    $legacy=Join-Path $local $title
    $null=[IO.Directory]::CreateDirectory($legacy)
    $example=Join-Path $legacy $entries[0]
    [IO.File]::WriteAllText($example,'per-version copy')
    Invoke-Fixture $setup 80
    if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $reg) -or
        [IO.File]::ReadAllText($example) -cne 'per-version copy') {throw 'Legacy copy changed'}
    [IO.File]::Delete($example)
    Invoke-Fixture $setup
    Test-Payload $entries $source $folder
    $record=Get-Item -LiteralPath $reg
    if ($record.GetValue('DisplayVersion') -ne $label -or
        $record.GetValue('InstallLocation') -ne $folder -or $record.GetValue('InstallCount') -ne 1 -or
        [IO.Directory]::GetFiles($legacy).Count -ne 0) {throw 'Missing shared entry or host-specific copy'}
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
    if ((Get-Item -LiteralPath $reg).GetValue('InstallCount') -ne 2) {throw 'Incorrect upgrade state'}
    Invoke-Fixture "$folder/Uninstall.exe"
    if ((Test-Path -LiteralPath $reg) -or [IO.File]::ReadAllText($note) -cne 'kept'){throw 'Removal damaged other files'}
    foreach ($name in $entries){if(Test-Path -LiteralPath "$folder/$name"){throw "Still installed: $name"}}
    Invoke-Fixture $setup 80
    Write-Output "$edition shared install, legacy conflict, locked-file refusal, upgrade, removal and foreign folder protection passed."
}
if (!$Test) {
    # Keep a separate product's record only if its previous checksum still matches.
    $manifest=Join-Path $out 'SHA256SUMS'
    $previous=if (Test-Path -LiteralPath $manifest){[IO.File]::ReadAllLines($manifest)}else{@()}
    $lines=foreach ($name in @('ImporterM3WE.prm',"M3WELink_${label}_x64-setup.exe","MMDLink_${label}_x64-setup.exe")) {
        $payload=Join-Path $out $name
        if (!(Test-Path -LiteralPath $payload -PathType Leaf)) {continue}
        $line=(Get-FileHash -Algorithm SHA256 -LiteralPath $payload).Hash.ToLowerInvariant()+'  '+$name
        if ($built -contains $name -or $previous -ccontains $line) {$line}
    }
    [IO.File]::WriteAllLines($manifest,[string[]]$lines,[Text.Encoding]::ASCII)
}
