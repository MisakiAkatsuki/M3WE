# Keep local file names in compiler diagnostics out of distributable binaries.
[CmdletBinding()]
param([ValidateSet('M3WE','MMDFileHost','Explorer')][string]$Product='M3WE')
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$prior=$env:CARGO_ENCODED_RUSTFLAGS
$flags=@()
if ($prior) {
    $flags+=$prior.Split([char]31)
} elseif ($env:RUSTFLAGS) {
    $flags+=$env:RUSTFLAGS.Trim() -split '\s+'
}
# The most specific mapping wins when a checkout is below the home directory.
foreach ($inputPath in @($env:USERPROFILE,$env:TEMP,$env:CARGO_HOME,$env:RUSTUP_HOME,$root)) {
    if (!$inputPath) {continue}
    $dir=[IO.Path]::GetFullPath($inputPath).TrimEnd('\','/')
    $flags+="--remap-path-prefix=$dir=/src"
    $flags+="--remap-path-prefix=$($dir.Replace('\','/'))=/src"
}
Push-Location -LiteralPath (Join-Path $root 'app')
try {
    $env:CARGO_ENCODED_RUSTFLAGS=$flags -join [char]31
    $binary="target/release/$Product.exe"
    if ($Product -eq 'Explorer') {
        $binary='target/release/m3we_explorer.dll'
        & cargo build --release --locked --manifest-path ../plugins/explorer/Cargo.toml --target-dir target
    } elseif ($Product -eq 'M3WE') {
        & node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle --features mme-runtime -- --locked
    } else {
        & cargo build --release --locked --features mmd-io --bin MMDFileHost
    }
    if ($LASTEXITCODE) {throw "Could not build $Product"}
    & node ../deploy/check-payload.mjs $binary
    if ($LASTEXITCODE) {throw "Inspect the release binary for $Product"}
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS=$prior
    Pop-Location
}
