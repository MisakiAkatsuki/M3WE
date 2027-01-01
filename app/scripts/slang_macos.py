"""Prepare the macOS 13 arm64 Slang compiler and stage its runtime files."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

VERSION = '2026.24.2'
CACHE = Path(__file__).resolve().parents[1] / 'target/slang'
COMPILER = 'Contents/MacOS/slangc'
PREFIX = 'Contents/Resources/Slang/'
SDK_NOTICES = (
    'LICENSE',
    *('LICENSES/' + name + '.txt' for name in (
        'Apache-2.0', 'BSL-1.0', 'CC-BY-4.0', 'LLVM-exception',
        'LicenseRef-UOI-NCSA', 'MIT', 'Unlicense')),
    *('third-party-notices/' + name for name in (
        'cmark-COPYING', 'glslang-LICENSE.txt', 'lz4-LICENSE',
        'miniz-LICENSE', 'spirv-tools-LICENSE', 'unordered_dense-LICENSE')),
)
EXTRA = {'third-party-notices/fast_float-LICENSE-MIT': 'fast_float/LICENSE-MIT',
         'third-party-notices/spirv-headers-LICENSE': 'spirv-headers/LICENSE'}
BUILD_INFO = PREFIX + 'M3WE-build.txt'
BUILD_TEXT = (f'M3WE builds Slang {VERSION} for macOS 13 arm64 from '
              f'https://github.com/shader-slang/slang/releases/tag/v{VERSION}\n'
              'M3WE modified source/slangc/main.cpp to disable GLSL input initialization.\n'
              'The bundled compiler is for HLSL input and does not need a GLSL module cache.\n').encode()
NOTICES = {PREFIX + name for name in (*SDK_NOTICES, *EXTRA)} | {BUILD_INFO}
# SHA-256 over the concatenated binary SHA-256 digests in sorted path order.
NOTICE_HASH = '31334aa04a97615af60441860cbb4604410ea4af6b26ac1d1c6b947fa1a0a833'

# gitlinks from shader-slang/slang v2026.24.2, with codeload archive hashes.
MODULES = {
    'cmark': ('swiftlang/swift-cmark', '924936d0427cb25a61169739a7660230bffa6ea6',
               '1c51659bd47c34df1c8976f893adc43ba039a98f6eac4fa95d53d1e08ba6072a'),
    'fast_float': ('fastfloat/fast_float', 'e0b53eaf63c6d00e0725788ef1dbb759aa321d79',
                    'f6259a3543e75ae705ec80835d1568622b444d389922dcc314af7250c26e8643'),
    'lua': ('lua/lua', '3fe7be956f23385aa1950dc31e2f25127ccfc0ea',
             '4776526f89abeea61cce41a056577859180dbb2d4cb6c1dad00955872a1007bb'),
    'lz4': ('lz4/lz4', '7f71be01f2c6f6b2c3cddb67eef8c38eab12ffd4',
             '199498e55cbc1f48cd60617c4e5e911da69759bb3e60f7ff8563b31bcf00db05'),
    'miniz': ('richgel999/miniz', '6ef6c68f4fcbb8287aa8edf9c6670804932f41c6',
               'd9ef3c09f98b0dba3aa60e520284ed54042b0baa86116312be3f36e26393ae27'),
    'spirv-headers': ('KhronosGroup/SPIRV-Headers', '127dc5fe0939f6669466a0ccef816f8b1f6c70fd',
                       '19a1b68b4abd7c09bdece08ceefccf99a1a5dedc4914137380324857a3bd95a1'),
    'unordered_dense': ('martinus/unordered_dense', '73f3cbb237e84d483afafc743f1f14ec53e12314',
                         '16188ed4804a670f6b00637a53e135190668dddc12b10f5233e20b403b9df9e2'),
    'vulkan': ('KhronosGroup/Vulkan-Headers', '387259ecf4b0fe0cfac161b1d0b0a74e42796710',
                'd90e6eb2ed69efce8cf49793404b09fbdb7066ea2b624f3f3ea3c8dbc5fa52a0'),
}


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def check_notices(contents):
    require(contents.keys() == NOTICES and contents[BUILD_INFO] == BUILD_TEXT and hashlib.sha256(b''.join(
        hashlib.sha256(contents[k]).digest() for k in sorted(contents) if k != BUILD_INFO
    )).hexdigest() == NOTICE_HASH, 'Missing or modified Slang notices')


def check_binary(binary):
    def read(*cmd):
        return subprocess.check_output([*cmd, binary], text=True)
    require(binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK),
            'Missing executable slangc')
    require(read('lipo', '-archs').strip() == 'arm64', 'Expected native arm64 slangc')
    require(re.search(r'(?m)^\s*minos 13\.0$', read('xcrun', 'vtool', '-show-build')),
            'Expected macOS 13.0 deployment target for slangc')
    deps = {line.split()[0] for line in read('otool', '-L').splitlines()[1:]}
    require(deps == {'/usr/lib/libc++.1.dylib', '/usr/lib/libSystem.B.dylib'},
            'slangc must be self-contained')
    subprocess.run(['codesign', '--verify', '--strict', binary], check=True)


def prepare(fetch):
    archives = CACHE / 'archives'
    archives.mkdir(parents=True, exist_ok=True)

    def source(name, url, digest):
        path = archives / name
        if fetch and not path.exists():
            with tempfile.TemporaryDirectory(dir=archives) as folder:
                tmp = Path(folder) / name
                subprocess.run(['curl', '--fail', '--location', '--proto', '=https',
                                '--output', tmp, url], check=True)
                require(hashlib.sha256(tmp.read_bytes()).hexdigest() == digest, 'Bad hash for ' + name)
                tmp.rename(path)
        require(path.is_file() and not path.is_symlink()
                and hashlib.sha256(path.read_bytes()).hexdigest() == digest,
                'Missing or modified ' + name + ' in target/slang/archives')
        return path

    # The upstream SDK executable requires macOS 26. Use only its license files.
    sdk = f'slang-{VERSION}-macos-aarch64.zip'
    with zipfile.ZipFile(source(sdk,
            f'https://github.com/shader-slang/slang/releases/download/v{VERSION}/{sdk}',
            '906075d0cf31aeb272399d423fe027d6743abe6419eab0edf1e7ce3b6f53871c')) as bundle:
        texts = {PREFIX + name: bundle.read(name) for name in SDK_NOTICES}
    upstream = 'https://codeload.github.com/'
    main = source(f'slang-{VERSION}.tar.gz', upstream + f'shader-slang/slang/tar.gz/refs/tags/v{VERSION}',
                  'd9911a04a817a172d02433c57bef9eef3c02177fd0ed306f5c77b1558f7c867b')
    modules = {name: source(f'{name}-{commit}.tar.gz', upstream + f'{repo}/tar.gz/{commit}', digest)
               for name, (repo, commit, digest) in MODULES.items()}
    with tempfile.TemporaryDirectory(dir=CACHE) as temp:
        work = Path(temp)
        src, build = work / 'source', work / 'build'
        src.mkdir()
        for path, archive in [(src, main), *((src / 'external' / k, v) for k, v in modules.items())]:
            subprocess.run(['tar', '-xzf', archive, '--strip-components=1', '-C', path], check=True)
        for name, path in EXTRA.items():
            texts[PREFIX + name] = (src / 'external' / path).read_bytes()
        # Only the private build tree is edited. M3WE always supplies -lang hlsl.
        # Initializing GLSL would try to cache a module inside the installed app.
        main_cpp = src / 'source/slangc/main.cpp'
        source_text = main_cpp.read_text(encoding='utf-8')
        setup = 'desc.enableGLSL = true;'
        require(source_text.count(setup) == 1, 'Unexpected Slang session initialization')
        main_cpp.write_text(source_text.replace(setup,
            'desc.enableGLSL = false; // Modified by M3WE for HLSL-only input.'), encoding='utf-8')
        texts[BUILD_INFO] = BUILD_TEXT
        check_notices(texts)
        # CMake may canonicalize /private/tmp to /tmp. Never embed local paths.
        paths = {str(work), str(work).removeprefix('/private') if str(work).startswith('/private/') else str(work)}
        flags = ' '.join(f'"-ffile-prefix-map={p}=/build/slang"' for p in sorted(paths))
        env = dict(os.environ, CFLAGS=flags, CXXFLAGS=flags, MACOSX_DEPLOYMENT_TARGET='13.0')
        disabled = ('SLANG_RHI SLANG_GLSLANG MIMALLOC GFX TESTS EXAMPLES SLANGD SLANGI '
                    'SLANGRT SLANG_PROXY CUDA OPTIX DXIL RECORD_REPLAY RELEASE_DEBUG_INFO')
        subprocess.run(['cmake', '-S', src, '-B', build, '-G', 'Ninja', '-DCMAKE_BUILD_TYPE=Release',
                        '-DCMAKE_OSX_ARCHITECTURES=arm64', '-DCMAKE_OSX_DEPLOYMENT_TARGET=13.0',
                        '-DSLANG_LIB_TYPE=STATIC', '-DSLANG_SLANG_LLVM_FLAVOR=DISABLE',
                        '-DFETCHCONTENT_FULLY_DISCONNECTED=ON', '-DSLANG_INSTALL_USER_SKILLS=OFF',
                        '-DSLANG_STANDARD_MODULE_DEVELOP_BUILD=OFF', '-DSLANG_EXCLUDE_TINT=ON',
                        *('-DSLANG_ENABLE_' + k + '=OFF' for k in disabled.split())], env=env, check=True)
        subprocess.run(['cmake', '--build', build, '--target', 'slangc'], env=env, check=True)
        exe = build / 'Release/bin/slangc'
        check_binary(exe)
        require(subprocess.check_output([exe, '-version'], stderr=subprocess.STDOUT,
                                        text=True).strip() == VERSION, 'Wrong Slang version')
        require(not list(exe.parent.glob('slang-*-module.bin')), 'Unexpected Slang module cache')
        require(not any(os.fsencode(p) in exe.read_bytes() for p in paths), 'Build path in slangc')
        for name, data in texts.items():
            file = CACHE / name
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_bytes(data)
        (CACHE / COMPILER).parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(exe, CACHE / COMPILER)
        (CACHE / COMPILER).chmod(0o755)
        (CACHE / 'build.sha256').write_text(fingerprint(), encoding='ascii')


def fingerprint():
    return hashlib.sha256(Path(__file__).read_bytes() + (CACHE / COMPILER).read_bytes()).hexdigest()


def install(root):
    stamp = CACHE / 'build.sha256'
    require(stamp.is_file() and (CACHE / COMPILER).is_file()
            and stamp.read_text(encoding='ascii') == fingerprint(),
            'Run python3 scripts/slang_macos.py to prepare the pinned compiler first')
    check_binary(CACHE / COMPILER)
    check_notices({name: (CACHE / name).read_bytes() for name in NOTICES})
    for name in sorted(NOTICES | {COMPILER}):
        file = root / name
        file.parent.mkdir(exist_ok=True, parents=True)
        with file.open('xb') as dst:
            dst.write((CACHE / name).read_bytes())
        file.chmod(0o755 if name == COMPILER else 0o644)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--fetch', action='store_true', help='Download missing pinned inputs before building')
    mode.add_argument('--install', type=Path, help='Stage a prepared compiler in a clean .app')
    args = parser.parse_args()
    if args.install:
        install(args.install)
    else:
        prepare(args.fetch)
