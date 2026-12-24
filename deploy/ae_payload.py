"""Transfer only locally compiled AE modules. Workers come from the CI build."""
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / 'app/target/release'
MODULES = {'M3WE': 'M3WE Importer', 'MMD': 'MMD Importer & Exporter'}
LIMIT = 64 * 1024 * 1024


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def require(test, message):
    if not test:
        raise SystemExit(message)


def entries(platform):
    for product, module in MODULES.items():
        if platform == 'windows':
            yield f'{module}/{module}.aex', product, module
            yield f'{module}/{product} Importer - Render.aex', product, product + ' Link'
        else:
            for name in (module, product + ' Link'):
                for item in ('Info.plist', 'MacOS/' + name, 'Resources/' + name + '.rsrc'):
                    yield f'{module}/{name}.plugin/Contents/{item}', product, name


def check(folder, meta):
    windows = meta['platform'] == 'windows'
    for rel, product, name in entries(meta['platform']):
        file = folder / rel
        require(file.resolve() == file.absolute() and file.is_file() and 0 < file.stat().st_size < LIMIT, rel)
        if windows:
            run('node', 'deploy/check-payload.mjs', file)
            # Pass filenames as data, including spaces and ampersands.
            info = json.loads(output('pwsh', '-NoProfile', '-CommandWithArgs',
                '[Diagnostics.FileVersionInfo]::GetVersionInfo($args[0]) | '
                'Select-Object ProductVersion,ProductName | ConvertTo-Json -Compress', file))
            require(info == dict(ProductVersion=meta['label'], ProductName=product+' Link'), rel)
            data = file.read_bytes()
            offset = int.from_bytes(data[60:64], 'little')
            require(data[offset+4:offset+6] == b'\x64\x86', 'Expected x64: '+rel)
        elif rel.endswith('.plist'):
            info = plistlib.loads(file.read_bytes())
            part = 'import' if name == MODULES[product] else 'effect'
            require(info['CFBundleExecutable'] == name and info['CFBundleVersion'] == meta['version']
                    and info['CFBundleShortVersionString'] == meta['version']
                    and info['CFBundleIdentifier'] == f'studio.m3we.ae.{product.lower()}.{part}', rel)
        elif '/MacOS/' in rel:
            run('python3', 'app/scripts/check-macos.py', file)


def build(meta, dest):
    require(not os.environ.get('CI') and not os.environ.get('GITHUB_ACTIONS'), 'Build AE modules locally.')
    require(os.environ.get('AE_SDK_EXAMPLES'), 'Set AE_SDK_EXAMPLES to your local SDK Examples directory.')
    require(not output('git', 'status', '--porcelain', '--', 'plugins/after-effects', 'app/src/macos',
                       'app/tauri.conf.json'), 'Commit plug-in source changes before building.')
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve()
        if meta['platform'] == 'windows':
            for product in MODULES:
                run('pwsh', '-NoProfile', '-File', 'plugins/after-effects/build.ps1',
                    '-Product', product, '-Destination', folder, '-PremiereSdk', '')
        else:
            run('bash', 'plugins/after-effects/build-macos.sh', folder)
        data = pack(meta, folder)
    dest.mkdir(parents=True, exist_ok=True)
    target = dest / f"AE-{meta['platform']}-{meta['label']}-{meta['commit'][:12]}.zip"
    with target.open('xb') as f:
        f.write(data)
    print(target, hashlib.sha256(data).hexdigest(), sep='\n')


def pack(meta, folder):
    check(folder, meta)
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('build.json', json.dumps(meta))
        for rel, _, _ in entries(meta['platform']):
            z.writestr(rel, (folder / rel).read_bytes())
    data = archive.getvalue()
    require(len(data) <= LIMIT, 'Oversized plug-in archive')
    return data


def unpack(data, digest, meta, folder, worker):
    require(len(data) <= LIMIT and hashlib.sha256(data).hexdigest() == digest, 'Incorrect SHA-256')
    names = ['build.json'] + [rel for rel, _, _ in entries(meta['platform'])]
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        require(sorted(z.namelist()) == sorted(names), 'Unexpected, repeated or missing files')
        require(sum(i.file_size for i in z.infolist()) <= LIMIT, 'Oversized payload')
        require(json.loads(z.read('build.json')) == meta, 'Wrong platform, version or source commit')
        folder.mkdir(parents=True, exist_ok=False)
        # Never extract arbitrary paths, permissions, links or helper executables.
        for rel in names[1:]:
            file = folder / rel
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(z.read(rel))
            if '/MacOS/' in rel:
                file.chmod(0o755)
    check(folder, meta)
    mmd = folder / MODULES['MMD']
    if meta['platform'] == 'windows':
        shutil.copyfile(worker, mmd / 'MMDFileHost.exe')
    else:
        for bundle in mmd.glob('*.plugin'):
            helpers = bundle / 'Contents/Helpers'
            helpers.mkdir()
            shutil.copyfile(worker, helpers / 'MMDFileHost').chmod(0o755)
            run('python3', 'app/scripts/check-macos.py', bundle)


def main():
    require(sys.platform in ('darwin', 'win32'), 'Run on Windows or macOS.')
    platform = 'windows' if sys.platform == 'win32' else 'macos'
    version = json.loads((ROOT / 'app/tauri.conf.json').read_text())['version']
    meta = dict(platform=platform, version=version, label=output('node', 'deploy/release.mjs', 'label'),
                commit=output('git', 'rev-parse', 'HEAD'))
    if sys.argv[1:2] == ['build'] and len(sys.argv) <= 3:
        build(meta, Path(sys.argv[2]) if len(sys.argv) == 3 else RELEASE / 'ae-input')
        return
    require(sys.argv[1:] == ['receive'], 'Expected build [output directory] or receive.')
    asset, sep, digest = os.environ['AE_INPUT'].partition(':')
    require(sep and re.fullmatch(r'[1-9][0-9]{0,19}', asset) and re.fullmatch(r'[0-9a-f]{64}', digest),
            'Pass asset ID and SHA-256 separated by a colon.')
    require(os.environ.get('GITHUB_SHA') == meta['commit'], 'Checkout mismatch')
    data = subprocess.check_output(['gh', 'api', '-H', 'Accept: application/octet-stream',
                                    'repos/{owner}/{repo}/releases/assets/'+asset], cwd=ROOT)
    worker = 'MMDFileHost.exe' if platform == 'windows' else 'MMDFileHost'
    unpack(data, digest, meta, RELEASE / 'AfterEffects', RELEASE / worker)


if __name__ == '__main__':
    main()
