# The product needs only Slang and its notices.
[CmdletBinding()]
param([string]$VerifyDirectory,[switch]$WithD3D9Comparison)
$ErrorActionPreference='Stop'
$app=(Resolve-Path -LiteralPath "$PSScriptRoot/../../app").Path
$stage=Join-Path $app 'target/mme'
$resources=@{}

function Get-VerifiedArchive([string]$local,[string]$url,[string]$sha) {
    if (!$local) {
        $cache=Join-Path $stage 'archives'
        $null=[IO.Directory]::CreateDirectory($cache)
        $local=Join-Path $cache ($sha+'.zip')
        if (!(Test-Path -LiteralPath $local)) {
            $incoming=Join-Path $cache ([guid]::NewGuid().ToString('N')+'.tmp')
            try {
                Invoke-WebRequest -Uri $url -OutFile $incoming
                if ((Get-FileHash -LiteralPath $incoming).Hash -ne $sha) {throw "Archive checksum mismatch: $url"}
                [IO.File]::Move($incoming,$local)
            } finally {
                if ([IO.File]::Exists($incoming)) { [IO.File]::Delete($incoming) }
            }
        }
    }
    $path=(Resolve-Path -LiteralPath $local).Path
    if ((Get-FileHash -LiteralPath $path).Hash -ne $sha) {throw "Archive checksum mismatch: $path"}
    return [IO.Compression.ZipFile]::OpenRead($path)
}

function Copy-MmeEntry($entry,[string]$path) {
    $stream=$entry.Open()
    try {
        $hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))
    } finally { $stream.Dispose() }
    if (!$VerifyDirectory) {
        $null=[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
        if (![IO.File]::Exists($path) -or (Get-FileHash -LiteralPath $path).Hash -ne $hash) {
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$path,$true)
        }
    }
    if ((Get-FileHash -LiteralPath $path).Hash -ne $hash) {throw "Incorrect MME file: $path"}
}

$slang=Get-VerifiedArchive $env:M3WE_SLANG_ARCHIVE 'https://github.com/shader-slang/slang/releases/download/v2026.24.2/slang-2026.24.2-windows-x86_64.zip' 'fb138ece3d9d67ecd34006a19cd08e60e089e3bbe2fab6949f6ae7f09bada757'
try {
    $dest=if ($VerifyDirectory) {(Resolve-Path -LiteralPath $VerifyDirectory).Path} else {$stage}
    foreach ($entry in $slang.Entries) {
        # Without slang-glsl-module.dll even HLSL compilation writes a
        # slang-glsl-module.bin cache next to the installed compiler.
        if ($entry.FullName -cmatch '^bin/(slangc\.exe|slang-compiler\.dll|slang-glsl-module\.dll)$') {
            $file=$entry.Name
        } elseif ($entry.FullName -cmatch '^(LICENSE|(?:LICENSES|third-party-notices)/[\w.-]+)$') {
            $file='Slang/'+$entry.FullName
        } else { continue }
        Copy-MmeEntry $entry (Join-Path $dest $file)
        $resources.Add("target/mme/$file",$file)
    }
    # Three x64 binaries, LICENSE, seven license texts and seven third-party notices.
    if ($resources.Count -ne 18) {throw 'Check the Slang SDK file list'}
} finally { $slang.Dispose() }
if ($VerifyDirectory) {
    $version=& "$dest/slangc.exe" -version 2>&1
    if ($LASTEXITCODE -ne 0 -or "$version".Trim() -ne '2026.24.2') {throw "Incorrect slangc: $version"}
    return
}

if (!$WithD3D9Comparison) {
    [pscustomobject]@{Resources=$resources}
    return
}

# Optional reference SDK for a local debug build. Never a packaging input.
$sdk=Join-Path $stage 'd3dx9'
$d3dx=Get-VerifiedArchive $env:M3WE_D3DX_ARCHIVE 'https://api.nuget.org/v3-flatcontainer/microsoft.dxsdk.d3dx/9.29.952.8/microsoft.dxsdk.d3dx.9.29.952.8.nupkg' 'ead0906ae8a26c18a7525da7490127a2110f7c58f18293738283e30e97c6ea4b'
try {
    foreach ($entry in $d3dx.Entries) {
        if ($entry.FullName -match '^build/native/(include/[\w-]+\.(h|inl)|release/lib/x64/d3dx9\.lib)$') {
            Copy-MmeEntry $entry (Join-Path $sdk $entry.Name)
        }
    }
} finally { $d3dx.Dispose() }
[pscustomobject]@{Sdk=$sdk;Resources=$resources}
