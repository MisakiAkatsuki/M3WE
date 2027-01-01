#!/bin/bash
# Native Apple Silicon build. Run npm ci first.
set -euo pipefail
app="$(cd "$(dirname "$0")/.." && pwd)"
cd "$app"
[[ "$(uname -sm)" == "Darwin arm64" ]] || { echo "An Apple Silicon Mac is required." >&2; exit 1; }
dest="${1:-$app/target/release/bundle/macos}"
export MACOSX_DEPLOYMENT_TARGET=13.0
# Prevent panic locations, generated code, and dependency paths from
# embedding the account name or the location of a local checkout.
export CARGO_ENCODED_RUSTFLAGS="$(python3 - <<'PY'
import os, shlex
flags = os.environ.get('CARGO_ENCODED_RUSTFLAGS', '').split('\x1f')
if not flags[0]:
    flags = shlex.split(os.environ.get('RUSTFLAGS', ''))
for directory, alias in [(os.environ.get('HOME'), '/build/home'),
                         (os.environ.get('CARGO_HOME'), '/build/cargo'),
                         (os.environ.get('RUSTUP_HOME'), '/build/rustup'),
                         (os.getcwd(), '/build/m3we')]:
    if directory:
        flags.append('--remap-path-prefix='+os.path.realpath(directory)+'='+alias)
print('\x1f'.join(flags))
PY
)"
npm run build
cargo build --release --locked --bins --features mmd-io,mme-runtime
work="$(mktemp -d "${TMPDIR:-/tmp}/m3we-app.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
out="$work/M3WE.app/Contents"
mkdir -p "$out/MacOS" "$out/Resources" "$dest"
cp target/release/M3WE "$out/MacOS/"
python3 scripts/slang_macos.py --install "$work/M3WE.app"
cp assets/M3WE.icns ../LICENSE "$out/Resources/"
cp assets/README.md "$out/Resources/Artwork.md"
node scripts/notices-macos.mjs > "$out/Resources/THIRD_PARTY_NOTICES.txt"
python3 - "$out/Info.plist" <<'PY'
from pathlib import Path
import json, sys, plistlib
config = json.loads(Path('tauri.conf.json').read_text())
mac = json.loads(Path('tauri.macos.conf.json').read_text())['bundle']
name, version, identifier = (config[k] for k in ('productName','version','identifier'))
assert version == json.loads(Path('package.json').read_text())['version']
uti = identifier+'.project'
doc = mac['fileAssociations'][0]
info = dict(CFBundleIdentifier=identifier, CFBundleName=name, CFBundleDisplayName=name,
            CFBundleVersion=version, CFBundleShortVersionString=version, CFBundleExecutable=name,
            CFBundlePackageType='APPL', CFBundleInfoDictionaryVersion='6.0', CFBundleIconFile='M3WE.icns',
            NSHighResolutionCapable=True, LSMinimumSystemVersion=mac['macOS']['minimumSystemVersion'],
            NSPrincipalClass='NSApplication', CFBundleLocalizations=['ja','en'], CFBundleDevelopmentRegion='ja',
            CFBundleDocumentTypes=[dict(CFBundleTypeName=doc['name'], CFBundleTypeRole=doc['role'],
                                        LSHandlerRank='Owner', LSItemContentTypes=[uti])],
            UTExportedTypeDeclarations=[dict(UTTypeIdentifier=uti, UTTypeDescription=doc['name'],
                UTTypeConformsTo=['public.data'], UTTypeTagSpecification={'public.filename-extension':doc['ext']})])
with open(sys.argv[1],'wb') as file:
    plistlib.dump(info,file)
PY
python3 scripts/quicklook-macos.py "$out"
python3 scripts/check-macos.py "$work/M3WE.app" target/release/MMDFileHost
ditto "$work/M3WE.app" "$dest/M3WE.app"
python3 scripts/check-macos.py "$dest/M3WE.app"
printf 'Built %s/M3WE.app\n' "$dest"
