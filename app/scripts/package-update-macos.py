"""Create an unsigned M3WE.app.tar.gz candidate for the release operator."""
import argparse
from datetime import date
import gzip
import hashlib
import json
from pathlib import Path
import plistlib
import stat
import subprocess
import sys
import tarfile


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def label(version):
    year, md, build = map(int, version.split('.'))
    day = date(2000 + year, md // 100, md % 100)
    require(10 <= year <= 99 and 1 <= build <= 65535 and version == f'{year}.{md}.{build}',
            'Invalid calendar version')
    return f'{day:%Y%m%d}.{build}'


def check_contents(root, version, identifier):
    expected = {'Contents/Resources/' + name for name in
                ('LICENSE', 'M3WE.icns', 'Artwork.md', 'THIRD_PARTY_NOTICES.txt')}
    executables = set()
    for name in ('M3WE', 'M3WEThumbnail', 'M3WEPreview'):
        base = 'Contents/' if name == 'M3WE' else f'Contents/PlugIns/{name}.appex/Contents/'
        expected.add(base + 'Info.plist')
        executables.add(base + 'MacOS/' + name)
        if name != 'M3WE':
            expected.add(base + '_CodeSignature/CodeResources')
    expected.update(executables)
    paths = set()
    for file in root.rglob('*'):
        mode = file.lstat().st_mode
        require(stat.S_ISDIR(mode) or stat.S_ISREG(mode), 'Unexpected link or special file')
        if stat.S_ISREG(mode):
            path = file.relative_to(root).as_posix()
            require(bool(mode & 0o111) == (path in executables), 'Unexpected executable mode')
            paths.add(path)
    require(paths == expected, 'Use a clean M3WE.app build with both Finder extensions')
    for executable in executables:
        binary = root / executable
        info = plistlib.loads((binary.parents[1] / 'Info.plist').read_bytes())
        role = binary.name[4:].lower()
        require(info['CFBundleExecutable'] == binary.name
                and info['CFBundleIdentifier'] == identifier + ('.' + role if role else '')
                and info['CFBundleVersion'] == info['CFBundleShortVersionString'] == version,
                'Unexpected application identity or version')
        with binary.open('rb') as file:
            require(file.read(8) == bytes.fromhex('cffaedfe0c000001'), 'Expected arm64')
    return sorted(expected)


def package(app, destination):
    base = Path(__file__).resolve().parents[1]
    config = json.loads((base / 'tauri.conf.json').read_text())
    version = config['version']
    require(app.name == 'M3WE.app' and app.is_dir() and not app.is_symlink(), 'Expected M3WE.app')
    root = app.resolve()
    dest = destination.resolve()
    require(root not in (dest, *dest.parents), 'Output must be outside the application')
    filename = dest / f'M3WE_{label(version)}_aarch64.app.tar.gz'
    files = check_contents(root, version, config['identifier'])
    resources = root / 'Contents/Resources'
    require((resources / 'Artwork.md').read_bytes() == (base / 'assets/README.md').read_bytes()
            and (resources / 'LICENSE').read_bytes() == (base.parent / 'LICENSE').read_bytes(),
            'Rebuild M3WE.app with the current license and artwork notice')
    subprocess.run([sys.executable, 'scripts/check-macos.py', str(root)], cwd=base, check=True)
    dest.mkdir(parents=True, exist_ok=True)
    # The reader accepts only regular files. Do not archive a local owner,
    # group, timestamp, extended attributes or the original checkout path.
    with filename.open('xb') as output:
        try:
            with gzip.GzipFile(filename='', fileobj=output, mode='wb', mtime=0) as stream:
                with tarfile.open(fileobj=stream, mode='w|', format=tarfile.USTAR_FORMAT) as archive:
                    for path in files:
                        with (root / path).open('rb') as source:
                            meta = (root / path).stat()
                            entry = tarfile.TarInfo('M3WE.app/' + path)
                            entry.size = meta.st_size
                            entry.mode = 0o755 if meta.st_mode & 0o111 else 0o644
                            archive.addfile(entry, source)
        except BaseException:
            filename.unlink()
            raise
    print(hashlib.sha256(filename.read_bytes()).hexdigest() + '  ' + filename.name)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('app', type=Path, help='clean M3WE.app from build-macos.sh')
    cli.add_argument('destination', type=Path, help='output directory')
    args = cli.parse_args()
    package(args.app, args.destination)
