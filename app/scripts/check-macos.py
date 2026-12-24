"""Check the local arm64 build for personal paths and signing identities."""
from pathlib import Path
import os
import pwd
import subprocess
import sys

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
        # Inspection only. The system linker emits the anonymous arm64 hash.
        result = subprocess.run(['codesign', '--display', '--verbose=4', str(file)],
                                check=True, capture_output=True, text=True)
        meta = result.stderr.splitlines()
        if ('Signature=adhoc' not in meta or 'TeamIdentifier=not set' not in meta or
                not any('linker-signed' in line for line in meta) or
                any(line.startswith('Authority=') for line in meta)):
            raise SystemExit('Expected anonymous linker output for '+file.name)
        print(file.name+' · arm64 linker output, no signing identity')
    if binaries == 0:
        raise SystemExit('Missing arm64 binary in '+root.name)
