[CmdletBinding()]
param(
    [string]$Sdk = $env:AE_SDK_EXAMPLES,
    [string]$PremiereSdk = $env:PR_SDK_EXAMPLES,
    [ValidateSet('M3WE','MMD')][string]$Product = 'M3WE',
    [string]$MmdHost = (Join-Path $PSScriptRoot '..\..\app\target\release\MMDFileHost.exe'),
    [string]$Destination = (Join-Path $PSScriptRoot '..\..\app\target\release\AfterEffects'),
    [ValidateSet('All','Import','Effect','Media')][string]$Target = 'All',
    [string]$Cuda = $env:CUDA_PATH
)
$ErrorActionPreference = 'Stop'
if (!$Sdk) {throw 'Specify -Sdk with the Examples directory of the After Effects SDK.'}
$Sdk = (Resolve-Path -LiteralPath $Sdk).Path
$mmd = $Product -eq 'MMD'
if ($mmd) {
    if ($Target -eq 'Media') {throw 'The optional MediaCore module is for M3WE only.'}
    $MmdHost = (Resolve-Path -LiteralPath $MmdHost).Path
    if ([IO.Path]::GetFileName($MmdHost) -ine 'MMDFileHost.exe') {throw 'Build MMDFileHost.exe first.'}
    $package = 'MMD Importer & Exporter'
} else {
    $package = 'M3WE Importer'
}
$Destination=Join-Path $Destination $package
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
# CUDA is a build-time dependency for the effect only. Use the VS 2022
# toolset for CUDA 12 when available; the host DLL uses no CUDA import lib.
$needGpu = $Target -in @('Effect','All')
if ($needGpu) {
    if (!$Cuda -or !(Test-Path -LiteralPath "$Cuda\bin\nvcc.exe")) {throw 'Set CUDA_PATH or specify -Cuda with the CUDA Toolkit directory to build the Link effects.'}
    $Cuda = (Resolve-Path -LiteralPath $Cuda).Path
}
$vs = if ($needGpu) {& $vswhere -latest -version '[17.0,18.0)' -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath}
if (!$vs) {$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath}
if (!$vs) {throw 'Install the Visual C++ x64 build tools.'}
$vc = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$vars = & $env:ComSpec /d /c "call ""$vc"" >nul && set"
if ($LASTEXITCODE) {throw 'vcvars64 failed.'}
foreach ($line in $vars) {
    if ($line -match '^([^=]+)=(.*)$') {[Environment]::SetEnvironmentVariable($Matches[1],$Matches[2],'Process')}
}
$work = Join-Path $env:TEMP "$Product-FileIO-AE-Release-x64"
$null=New-Item -ItemType Directory -Path $work,$Destination -Force
$Destination=(Resolve-Path -LiteralPath $Destination).Path
$utf8=[System.Text.UTF8Encoding]::new($false)
$scripts = ''
$shared=Join-Path $PSScriptRoot 'shared'
$branch=Join-Path $PSScriptRoot $(if ($mmd) {'mmd-link'} else {'m3we-link'})
$sources = @('Rig','Project','Refresh')
if ($mmd) { $sources += @('Vmd','VmdExport') }
if ($Target -ne 'Effect' -and $Target -ne 'Media') {foreach ($source in $sources) {
    $dir = if ($source -in @('Vmd','VmdExport')) {$branch} else {$shared}
    $jsx = [IO.File]::ReadAllText((Join-Path $dir "$source.jsx")).Trim()
    $scripts += "inline constexpr char $($source.ToLowerInvariant())Script[] = R""JSX($jsx)JSX"";"
}}
[IO.File]::WriteAllText((Join-Path $work 'Scripts.h'),$scripts,$utf8)
$opts=@('/nologo','/std:c++20','/EHsc','/utf-8','/MT','/O2','/W3','/DNDEBUG','/DWIN32','/D_WINDOWS',"/I$work",
        "/I$Sdk\Headers","/I$Sdk\Headers\SP","/I$Sdk\Headers\Win","/I$Sdk\Resources","/I$Sdk\Util")
$defines=@()
if ($mmd) { $defines+= '/DSM_MMD_IO' }
$opts+=@("/I$shared","/I$branch")
$opts+=$defines
function Invoke-BuildStep([string]$exe,[string[]]$params) {
    & $exe @params
    if ($LASTEXITCODE) {throw "$exe failed ($LASTEXITCODE)"}
}
function Write-ResourceInput([string]$source,[string]$output) {
    $content=& cl.exe /nologo /EP /TC "/I$Sdk\Headers" /DMSWindows @defines $source
    if ($LASTEXITCODE) {throw "PiPL preprocessing failed: $source"}
    [IO.File]::WriteAllLines($output,[string[]]$content,[Text.Encoding]::ASCII)
}
$calendar=(Get-Content -Raw -LiteralPath "$PSScriptRoot/../../app/tauri.conf.json" | ConvertFrom-Json).version
if ($calendar -notmatch '^(\d\d)\.(\d{3,4})\.(\d+)$'){throw 'Use a dated application version.'}
$year=2000+[int]$Matches[1]
$month=[Math]::Floor([int]$Matches[2]/100)
$day=[int]$Matches[2]%100
$revision=[int]$Matches[3]
$date=[datetime]::new($year,$month,$day)
$display=$date.ToString('yyyyMMdd',[Globalization.CultureInfo]::InvariantCulture)+'.'+$revision
# Adobe's PiPL field is a packed API value. Keep it distinct from the file
# version visible in Explorer and in the installer.
$versionResource=@"
1 VERSIONINFO
 FILEVERSION $year,$month,$day,$revision
 PRODUCTVERSION $year,$month,$day,$revision
 FILEOS 0x40004L
 FILETYPE 0x2L
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "CompanyName", "MisakiAkatsuki\0"
   VALUE "ProductName", "$Product Link\0"
   VALUE "FileDescription", "$Product Link for After Effects\0"
   VALUE "FileVersion", "$display\0"
   VALUE "ProductVersion", "$display\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"@
Push-Location -LiteralPath $work
try {
    [IO.File]::WriteAllText("$work\Version.rc",$versionResource,[Text.Encoding]::ASCII)
    Invoke-BuildStep 'rc.exe' @('/nologo','/foVersion.res','Version.rc')
    if (!$mmd -and ($Target -eq 'Media' -or ($Target -eq 'All' -and $PremiereSdk))) {
        if (!$PremiereSdk) {throw 'Specify -PremiereSdk with the Examples directory of the Premiere SDK.'}
        Invoke-BuildStep 'rc.exe' @('/nologo','/foMedia.res',"$branch\Media.rc")
        Invoke-BuildStep 'cl.exe' @('/nologo','/std:c++20','/EHsc','/utf-8','/MT','/O2','/W3','/DNDEBUG','/DWIN32','/D_WINDOWS',
          '/DPRWIN_ENV','/DMSWindows',"/I$work","/I$shared","/I$PremiereSdk\Headers",'/LD',"$branch\Media.cpp",'Media.res','Version.res',
          '/link','/INCREMENTAL:NO','/DYNAMICBASE','/NXCOMPAT','/OUT:ImporterM3WE.prm')
        Copy-Item -LiteralPath 'ImporterM3WE.prm' -Destination $Destination -Force
        if ($Target -eq 'Media') {return}
    }
    $common=@("$Sdk\Util\AEGP_SuiteHandler.cpp","$Sdk\Util\MissingSuiteError.cpp")
    Invoke-BuildStep 'cl.exe' ($opts+@('/c','/MP')+$common)
    foreach ($name in @('Import','Effect')) {
        if ($Target -ne 'All' -and $Target -ne $name) {continue}
        Write-ResourceInput "$shared\$name.r" "$work\$name.rr"
        Invoke-BuildStep "$Sdk\Resources\PiPLtool.exe" @("$work\$name.rr","$work\$name.rrc")
        Write-ResourceInput "$work\$name.rrc" "$work\$name.rc"
        Invoke-BuildStep 'rc.exe' @('/nologo',"/fo$name.res","$name.rc")
        if ($name -eq 'Effect') {
            # Include native Turing/Ampere code and forward-compatible PTX.
            Invoke-BuildStep "$Cuda\bin\nvcc.exe" @('--fatbin','-O3',
                '--generate-code=arch=compute_75,code=[sm_75,compute_75]',
                '--generate-code=arch=compute_80,code=sm_80',
                '-o','Transfer.fatbin',"$shared\Transfer.cu")
            $bytes = [IO.File]::ReadAllBytes((Join-Path $work 'Transfer.fatbin'))
            $body = [System.Text.StringBuilder]::new()
            $null = $body.AppendLine('alignas(16) inline constexpr unsigned char transferBinary[] = {')
            for ($k=0; $k -lt $bytes.Length; $k+=64) {
                $last=[Math]::Min($k+63,$bytes.Length-1)
                $null = $body.AppendLine(($bytes[$k..$last] -join ',') + ',')
            }
            $null = $body.AppendLine('};')
            [IO.File]::WriteAllText((Join-Path $work 'TransferBinary.h'),$body.ToString(),$utf8)
            $opts+="/I$Cuda\include"
        }
        $file=if ($name -eq 'Import') {"$package.aex"} else {"$Product Importer - Render.aex"}
        Invoke-BuildStep 'cl.exe' ($opts+@('/LD',"$shared\$name.cpp",'AEGP_SuiteHandler.obj','MissingSuiteError.obj',
                  "$name.res",'Version.res','User32.lib','Comdlg32.lib','Shell32.lib','/link','/INCREMENTAL:NO','/OPT:REF','/OPT:ICF','/DYNAMICBASE','/NXCOMPAT',"/OUT:$file"))
        Copy-Item -LiteralPath $file -Destination $Destination -Force
        Write-Output (Join-Path $Destination $file)
    }
    if ($mmd) { Copy-Item -LiteralPath $MmdHost -Destination $Destination -Force }
} finally { Pop-Location }
