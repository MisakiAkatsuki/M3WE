#!/bin/bash
# Build native AE plug-ins for Apple Silicon. The Adobe SDK is a build input only.
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$src/../../app" && pwd)"
sdk="${AE_SDK_EXAMPLES:?Set AE_SDK_EXAMPLES to the After Effects SDK Examples directory}"
dest="${1:-$app/target/release/AfterEffects}"
helper="${MMD_HOST:-$app/target/release/MMDFileHost}"
[[ -r "$sdk/Headers/AEConfig.h" && -x "$helper" ]] || {
    echo "Provide the AE SDK and build the mmd-io binaries first." >&2
    exit 1
}
xcrun lipo -verify_arch arm64 "$helper"
version="$(plutil -extract version raw -o - "$app/tauri.conf.json")"
work="$(mktemp -d "${TMPDIR:-/tmp}/m3we-ae.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir -p "$dest"
flags=("-ffile-prefix-map=$HOME=/build/home" "-ffile-prefix-map=$src=/build/plugin" "-ffile-prefix-map=$sdk=/build/sdk" -arch arm64 -mmacosx-version-min=13.0 -O2 -DNDEBUG -fvisibility=hidden -fblocks)
headers=(-I"$sdk/Headers" -I"$sdk/Headers/SP" -I"$sdk/Util" -I"$sdk/Resources"
         -I"$src/shared" -I"$src/mmd-link" -I"$app/src/macos" -I"$work")
cxx=(-std=c++20 -fvisibility-inlines-hidden -Wno-deprecated-declarations -Wno-multichar)
for name in AEGP_SuiteHandler MissingSuiteError; do
    xcrun clang++ "${flags[@]}" "${cxx[@]}" "${headers[@]}" -c "$sdk/Util/$name.cpp" -o "$work/$name.o"
done
xcrun clang "${flags[@]}" -fobjc-arc -c "$app/src/macos/metal.m" -o "$work/metal.o"
for product in M3WE MMD; do
    module="M3WE Importer"
    defines=()
    resources=(-d __MACH__ -d __APPLE__ -d __arm64__ -d __LP64__)
    if [[ "$product" == MMD ]]; then
        module='MMD Importer & Exporter'
        defines=(-DSM_MMD_IO)
        resources+=(-d SM_MMD_IO)
    fi
    python3 - "$src" "$work/Scripts.h" "$product" <<'PY'
from pathlib import Path
import sys
src, out = map(Path, sys.argv[1:3])
scripts = [src/'shared'/(key+'.jsx') for key in ('Rig','Project','Refresh')]
if sys.argv[3] == 'MMD':
    scripts.extend(src/'mmd-link'/(key+'.jsx') for key in ('Vmd','VmdExport'))
with out.open('w', encoding='utf-8') as stream:
    for script in scripts:
        text = script.read_text(encoding='utf-8-sig').strip()
        assert ')JSX"' not in text
        stream.write('inline constexpr char '+script.stem.lower()+'Script[]=R"JSX('+text+')JSX";\n')
PY
    for part in Import Effect; do
        if [[ "$part" == Import ]]; then name="$module"; kind=AEgx
        else name="$product Link"; kind=eFKT; fi
        bundle="$work/$name.plugin"
        out="$bundle/Contents"
        mkdir -p "$out/MacOS" "$out/Resources"
        xcrun clang++ "${flags[@]}" "${cxx[@]}" "${headers[@]}" ${defines[@]+"${defines[@]}"} \
            -x objective-c++ -fobjc-arc -c "$src/shared/$part.cpp" -o "$work/link.o"
        xcrun clang++ "${flags[@]}" -bundle "$work/"*.o -framework AppKit -framework Metal \
            -o "$out/MacOS/$name"
        xcrun Rez -useDF "${resources[@]}" -i "$sdk/Headers" -i "$sdk/Resources" \
            -o "$out/Resources/$name.rsrc" "$src/shared/$part.r"
        python3 - "$out/Info.plist" "$name" "$product" "$part" "$kind" "$version" <<'PY'
import plistlib, sys
_, path, name, product, part, kind, version = sys.argv
info = dict(CFBundleIdentifier='studio.m3we.ae.'+product.lower()+'.'+part.lower(),
            CFBundleExecutable=name, CFBundleName=name, CFBundleInfoDictionaryVersion='6.0',
            CFBundleVersion=version, CFBundleShortVersionString=version,
            CFBundlePackageType=kind, CFBundleSignature='FXTC', LSMinimumSystemVersion='13.0')
with open(path, 'wb') as stream:
    plistlib.dump(info, stream)
PY
        if [[ "$product" == MMD ]]; then
            mkdir -p "$out/Helpers"
            cp "$helper" "$out/Helpers/MMDFileHost"
        fi
        python3 "$app/scripts/check-macos.py" "$bundle"
        mkdir -p "$dest/$module"
        ditto "$bundle" "$dest/$module/$name.plugin"
    done
done
printf 'Built %s plug-ins in %s\n' "$version" "$dest"
