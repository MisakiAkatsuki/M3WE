"""Check the local arm64 build for personal paths and signing identities."""
from pathlib import Path
import os
import pwd
import plistlib
import subprocess
import sys

import slang_macos as slang

account = pwd.getpwuid(os.getuid())
private = {account.pw_dir, str(Path.home()), os.getcwd()}
private.update(os.environ.get(name, '') for name in ('CARGO_HOME', 'RUSTUP_HOME', 'AE_SDK_EXAMPLES'))
if len(account.pw_name) >= 8:
    private.add(account.pw_name)
real_name = account.pw_gecos.split(',')[0].strip()
if len(real_name) >= 6 and real_name != account.pw_name:
    private.add(real_name)
patterns = [name.encode(enc) for name in private if len(name) > 3
            for enc in ('utf-8', 'utf-16le', 'utf-16be')]

for name in sys.argv[1:]:
    root = Path(name)
    if not root.exists():
        raise SystemExit('Missing product '+root.name)
    # Also check the editor component staged for the per-user installer.
    app = root if root.name == 'M3WE.app' else root / 'Applications/M3WE.app'
    if app == root or app.exists():
        if {p.name for p in (app / 'Contents/MacOS').iterdir()} != {'M3WE', 'slangc'}:
            raise SystemExit('Expected only M3WE and slangc in Contents/MacOS. Use a clean build folder.')
        slang.check_binary(app / slang.COMPILER)
        texts = {}
        for path in (app / slang.PREFIX).rglob('*'):
            if path.is_symlink():
                raise SystemExit('Unexpected link under Slang notices')
            if path.is_file():
                texts[path.relative_to(app).as_posix()] = path.read_bytes()
        slang.check_notices(texts)
    binaries = 0
    files = list(root.rglob('*')) if root.is_dir() else [root]
    for file in files:
        if not file.is_file():
            continue
        data = file.read_bytes()
        if any(marker in data for marker in patterns):
            raise SystemExit('Local build path or account information found in '+file.name)
        if data[:4] != b'\xcf\xfa\xed\xfe':
            continue
        binaries += 1
        if int.from_bytes(data[4:8], 'little') != 0x0100000c:
            raise SystemExit('Expected arm64 architecture for '+file.name)
        # The two sandboxed Finder extensions are the only Xcode-built targets.
        result = subprocess.run(['codesign', '--display', '--verbose=4', str(file)],
                                check=True, capture_output=True, text=True)
        meta = result.stderr.splitlines()
        if ('Signature=adhoc' not in meta or 'TeamIdentifier=not set' not in meta or
                any(line.startswith('Authority=') for line in meta)):
            raise SystemExit('Unexpected signing identity for '+file.name)
        if (file.name in {'M3WEThumbnail', 'M3WEPreview'} and
                file.parts[-7:] == ('M3WE.app', 'Contents', 'PlugIns', file.name+'.appex',
                                    'Contents', 'MacOS', file.name)):
            bundle = file.parents[2]
            rights = subprocess.run(['codesign', '--display', '--entitlements', '-', '--xml',
                                     str(bundle)], check=True, capture_output=True)
            if plistlib.loads(rights.stdout) != {'com.apple.security.app-sandbox': True}:
                raise SystemExit('Unexpected entitlements for '+file.name)
            subprocess.run(['codesign', '--verify', '--strict', str(bundle)], check=True)
            print(file.name+' · arm64 local Xcode build, sandbox only, no signing identity')
            continue
        if not any('linker-signed' in line for line in meta):
            raise SystemExit('Expected anonymous linker output for '+file.name)
        print(file.name+' · arm64 linker output, no signing identity')
    if binaries == 0:
        raise SystemExit('Missing arm64 binary in '+root.name)
