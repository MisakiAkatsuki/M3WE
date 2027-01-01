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

import slang_macos as slang


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def label(version):
    year, md, build = map(int, version.split('.'))
    day = date(2000 + year, md // 100, md % 100)
    require(10 <= year <= 99 and 1 <= build <= 65535 and version == f'{year}.{md}.{build}',
            'Invalid calendar version')
    return f'{day:%Y%m%d}.{build}'


def layout():
    expected = {'Contents/Resources/' + name for name in
                ('LICENSE', 'M3WE.icns', 'Artwork.md', 'THIRD_PARTY_NOTICES.txt')}
    executables = set()
    for name in ('M3WE', 'M3WEThumbnail', 'M3WEPreview'):
        base = 'Contents/' if name == 'M3WE' else f'Contents/PlugIns/{name}.appex/Contents/'
        expected.add(base + 'Info.plist')
        executables.add(base + 'MacOS/' + name)
        if name != 'M3WE':
            expected.add(base + '_CodeSignature/CodeResources')
    executables.add(slang.COMPILER)
    expected.update(slang.NOTICES)
    expected.update(executables)
    return expected, executables


def identity(data, name, version, identifier):
    info = plistlib.loads(data)
    role = name[4:].lower()
    require(info['CFBundleExecutable'] == name
            and info['CFBundleIdentifier'] == identifier + ('.' + role if role else '')
            and info['CFBundleVersion'] == info['CFBundleShortVersionString'] == version,
            'Unexpected application identity or version')


def check_contents(root, version, identifier):
    expected, executables = layout()
    paths = set()
    for file in root.rglob('*'):
        mode = file.lstat().st_mode
        require(stat.S_ISDIR(mode) or stat.S_ISREG(mode), 'Unexpected link or special file')
        if stat.S_ISREG(mode):
            path = file.relative_to(root).as_posix()
            require(bool(mode & 0o111) == (path in executables), 'Unexpected executable mode')
            paths.add(path)
    require(paths == expected, 'Use a clean M3WE.app build with Slang and both Finder extensions')
    for executable in executables:
        binary = root / executable
        if executable != slang.COMPILER:
            identity((binary.parents[1] / 'Info.plist').read_bytes(), binary.name, version, identifier)
        with binary.open('rb') as file:
            require(file.read(8) == bytes.fromhex('cffaedfe0c000001'), 'Expected arm64')
    return sorted(expected)


def sha256(filename):
    digest = hashlib.sha256()
    with filename.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(block)
    return digest.hexdigest()


def inspect_archive(filename, expected_hash):
    """Check the Mac build on the signing machine without unpacking or running it."""
    base = Path(__file__).resolve().parents[1]
    config = json.loads((base / 'tauri.conf.json').read_text(encoding='utf-8'))
    version = config['version']
    require(filename.name == f'M3WE_{label(version)}_aarch64.app.tar.gz'
            and not filename.is_symlink() and filename.is_file(), 'Unexpected update path')
    require(0 < filename.stat().st_size <= 512 * 1024**2, 'Update is empty or too large')
    actual = sha256(filename)
    require(actual == expected_hash.lower(), 'Mac build SHA-256 does not match')
    expected, executables = layout()
    roles = {exe.rsplit('/', 2)[0] + '/Info.plist': exe.rsplit('/', 1)[1]
             for exe in executables if exe != slang.COMPILER}
    notices = {'Contents/Resources/LICENSE': base.parent / 'LICENSE',
               'Contents/Resources/Artwork.md': base / 'assets/README.md'}
    slang_texts = {}
    remaining = 512 * 1024**2
    with tarfile.open(filename, 'r|gz') as archive:
        for item in archive:
            name = item.name.removeprefix('M3WE.app/')
            require(name != item.name and name in expected and item.type == tarfile.REGTYPE,
                    'Unexpected, repeated or non-regular archive entry')
            expected.remove(name)
            require(item.mode == (0o755 if name in executables else 0o644)
                    and not (item.uid or item.gid or item.uname or item.gname
                             or item.linkname or item.pax_headers or item.mtime),
                    'Unexpected permissions or metadata')
            require(0 < item.size <= remaining, 'Unexpected file size')
            remaining -= item.size
            if name in executables:
                require(archive.extractfile(item).read(8) == bytes.fromhex('cffaedfe0c000001'),
                        'Expected arm64')
            elif name in slang.NOTICES:
                require(item.size <= 1024**2, 'Slang notice too large')
                slang_texts[name] = archive.extractfile(item).read()
            elif name in roles or name in notices:
                require(item.size <= 1024**2, 'Metadata too large')
                data = archive.extractfile(item).read()
                if name in roles:
                    identity(data, roles[name], version, config['identifier'])
                else:
                    require(data.replace(b'\r\n', b'\n') == notices[name].read_bytes().replace(b'\r\n', b'\n'),
                            'License or artwork notice differs from this checkout')
    require(not expected, 'Incomplete application bundle')
    slang.check_notices(slang_texts)
    print(f'Checked {filename.name}, Slang and both Finder extensions ({actual})')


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
    print(sha256(filename) + '  ' + filename.name)


if __name__ == '__main__' and sys.argv[1:2] == ['--inspect']:
    cli = argparse.ArgumentParser(description=inspect_archive.__doc__)
    cli.add_argument('--inspect', type=Path, required=True)
    cli.add_argument('--sha256', required=True)
    args = cli.parse_args()
    inspect_archive(args.inspect, args.sha256)
elif __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('app', type=Path, help='clean M3WE.app from build-macos.sh')
    cli.add_argument('destination', type=Path, help='output directory')
    args = cli.parse_args()
    package(args.app, args.destination)
