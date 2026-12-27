"""Package tested native installers and signed updates without any signing credentials."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from zipfile import ZIP_STORED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
REPO = 'MisakiAkatsuki/M3WE'
WEB = 'https://github.com/' + REPO
GUIDE = 'https://sunrisemoon.net/program/m3we/guide/'


def check(ok, reason):
    if not ok:
        raise ValueError(reason)


def run(*args, capture=False):
    result = subprocess.run(args, cwd=ROOT, check=True, stdout=subprocess.PIPE if capture else None)
    if capture:
        return result.stdout.decode('utf-8').strip()


def api(path, *args):
    return json.loads(run('gh', 'api', f'repos/{REPO}/{path}', *args, capture=True))


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def sources(label):
    installers = {
        'M3WE_Windows_x64.zip': f'M3WE_{label}_x64-full-setup.exe',
        'MMDLink_Windows_x64.zip': f'MMDLink_{label}_x64-setup.exe',
        'M3WE_macOS_arm64.zip': f'M3WE_{label}_arm64.pkg',
        'MMDLink_macOS_arm64.zip': f'MMDLink_{label}_arm64.pkg',
    }
    editor = f'M3WE_{label}_x64-setup.exe'
    mac = f'M3WE_{label}_aarch64.app.tar.gz'
    return installers, [editor, editor + '.sig', mac, mac + '.sig']


def input_digest(files):
    # The annotated tag binds the version to the files tested on both machines.
    data = ''.join(f'{files[name]}  {name}\n' for name in sorted(files))
    return hashlib.sha256(data.encode('ascii')).hexdigest()


def instructions(label, product, platform, installer):
    date, build = label.split('.')
    mac = platform == 'macOS_arm64'
    editor = product == 'M3WE'
    title = 'M3WE' if editor else 'MMD Link'
    os_name = 'Mac (Apple silicon)' if mac else 'Windows x64'
    note = [
        f'{title}  {date}（ビルド{build}）  {os_name}',
        'English follows Japanese.',
        '',
        ('Appleシリコン搭載のMac、macOS 13以降' if mac else 'Windows 11（x64）')
        + ('' if editor else ' ／ After Effects用'),
    ]
    english = [
        f'{title}  {date} (build {build})  {os_name}',
        ('Apple silicon Mac with macOS 13 or later' if mac else 'Windows 11 (x64)')
        + ('' if editor else ' / After Effects plug-in'),
    ]
    if editor:
        note += [
            '' if mac else 'WebView2と、VulkanまたはDirectX 12対応のGPUが必要です。',
            '1. 作品を保存してM3WEを終了します。プラグインを入れる場合はAfter EffectsとPremiere Proも終了してください。',
            f'2. {installer} を開きます。',
            '3. After Effectsが検出された場合は、使うプラグインにチェックを入れます。本体だけを使う場合は両方のチェックを外します。',
            '   M3WE Link    After Effectsで.m3weの作品を開く',
            '   MMD Link     After EffectsでPMMを開き、VMDを読み書きする',
            ('4. Finderの「移動」→「ホーム」→「アプリケーション」からM3WEを開きます。' if mac else
             '4. スタートメニューからM3WEを開きます。プラグインの導入には管理者権限が必要です。'),
            '',
            '初期設定では、前回の確認から24時間以上経過すると、次回の起動時に本体の更新を確認します。',
            '手動で確認するには「ヘルプ」→「更新を確認…」を選びます。プラグインはインストーラーで更新してください。',
        ]
        english += [
            '' if mac else 'Requires WebView2 and a GPU with Vulkan or DirectX 12 support.',
            '1. Save your work and quit M3WE. Quit After Effects and Premiere Pro before installing plug-ins.',
            f'2. Open {installer}.',
            '3. If setup detects After Effects, choose the plug-ins you need. Clear both checkboxes to install only the editor.',
            '   M3WE Link    Open .m3we projects in After Effects.',
            '   MMD Link     Open PMM projects and import or export VMD files in After Effects.',
            ('4. In Finder, choose Go > Home > Applications and open M3WE.' if mac else
             '4. Open M3WE from the Start menu. Installing plug-ins requires administrator privileges.'),
            '',
            'By default, M3WE checks for updates at startup when at least 24 hours have passed since the last check.',
            'Choose Help > Check for updates… to check manually. Use the installer to update plug-ins separately.',
        ]
    else:
        note += [
            'After EffectsでPMMを開き、VMDを読み書きできます。M3WE本体は不要です。',
            '統合版でMMD Linkを選んだ場合は、単体版の追加は不要です。',
            '',
            '1. 作業を保存し、After EffectsとPremiere Proを終了します。',
            f'2. {installer} を開きます。' + ('' if mac else '管理者権限が必要です。'),
            '3. After Effectsを起動し、「ファイル」→「読み込み」からMMD ProjectまたはMMD Motionを選びます。',
            '更新するときは、新しい版のインストーラーを使います。',
        ]
        english += [
            'Open PMM projects and import or export VMD files in After Effects without M3WE.',
            'Skip this installer if you already selected MMD Link in the editor installer.',
            '',
            '1. Save your work and quit After Effects and Premiere Pro.',
            f'2. Open {installer}.' + ('' if mac else ' You need administrator privileges.'),
            '3. In After Effects, choose File > Import > MMD Project or MMD Motion.',
            'To update, run the latest installer.',
        ]
    note += [
        '',
        'この版にはAppleのDeveloper IDによる署名と公証がありません。' if mac else 'この版は未署名です。',
        'OSの設定によってはインストールや起動が制限されます。入手元を確認できないファイルは開かないでください。',
        '',
        '操作ガイド　https://sunrisemoon.net/program/m3we/guide/',
        '配布ページ　https://sunrisemoon.net/program/m3we/#download',
    ]
    english += [
        '',
        'This build has no Developer ID signature or Apple notarization.' if mac else 'This build is unsigned.',
        'Your system may restrict installation or launch. Only open files from a source you can verify.',
        '',
        'Guide      https://sunrisemoon.net/program/m3we/guide/en.html',
        'Downloads  https://sunrisemoon.net/program/m3we/en.html#download',
    ]
    return ('\r\n'.join(note + ['', '-----', ''] + english) + '\r\n').encode('utf-8')


def archive(installer, output, label):
    product, os_name = output.stem.split('_', 1)
    readme = instructions(label, product, os_name, installer.name)
    day = (int(label[:4]), int(label[4:6]), int(label[6:8]), 0, 0, 0)
    # Native packages are already compressed. Storing them also makes all four
    # ZIPs byte-identical across Python platforms and zlib versions.
    with ZipFile(output, 'x', compression=ZIP_STORED) as package:
        for name, content in ((installer.name, installer.read_bytes()), ('README.txt', readme)):
            info = ZipInfo(name, day)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            package.writestr(info, content)
    with ZipFile(output) as package:
        check(package.namelist() == [installer.name, 'README.txt'], 'Unexpected ZIP entries')
        check(package.read(installer.name) == installer.read_bytes()
              and package.read('README.txt') == readme, 'ZIP readback failed')


def release_notes(label, changes):
    base = f'{WEB}/releases/download/v{label}/'
    return (
        f'[Windows 11 x64]({base}M3WE_Windows_x64.zip) · '
        f'[Mac (Apple silicon)]({base}M3WE_macOS_arm64.zip) · '
        f'[操作ガイド]({GUIDE}) · [User Guide]({GUIDE}en.html)\n\n'
        f'MMD Link 単体版 / Standalone MMD Link for After Effects — '
        f'[Windows]({base}MMDLink_Windows_x64.zip) · [Mac]({base}MMDLink_macOS_arm64.zip)\n\n'
        + changes + '\n'
    )


def prepare(label, inputs, output, expected=None):
    installers, updates = sources(label)
    names = set(installers.values()) | set(updates)
    check({p.name for p in inputs.iterdir()} == names, 'Provide exactly the eight release inputs')
    for name in names:
        path = inputs / name
        check(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= 512 * 1024**2,
              f'Invalid input size or type: {name}')
    digest = input_digest({name: sha(inputs / name) for name in names})
    if expected is not None:
        check(digest == expected, 'The tested files do not match the tag')
    for name in installers.values():
        if name.endswith('.exe'):
            run('node', 'deploy/check-payload.mjs', inputs / name)
        else:
            with (inputs / name).open('rb') as f:
                check(f.read(4) == b'xar!', 'Expected a macOS installer')
    run(sys.executable, 'app/scripts/package-update-macos.py', '--inspect', inputs / updates[2],
        '--sha256', sha(inputs / updates[2]))
    output.mkdir(parents=True, exist_ok=False)
    feed = output / 'updates'
    versioned = feed / f'v{label}'
    versioned.mkdir(parents=True)
    for name in updates:
        shutil.copyfile(inputs / name, versioned / name)
    run('node', 'deploy/release.mjs', 'stage', feed)
    run('node', 'deploy/release.mjs', 'verify-stage', feed)
    public = output / 'assets'
    public.mkdir()
    for name, source in installers.items():
        archive(inputs / source, public / name, label)
    for name in (updates[0], updates[2]):
        shutil.copyfile(versioned / name, public / name)
    shutil.copyfile(feed / 'latest.json', public / 'latest.json')
    info = json.loads((public / 'latest.json').read_text(encoding='utf-8'))
    (output / 'notes.md').write_text(release_notes(label, info['notes']), encoding='utf-8')
    print('inputs-sha256: ' + digest)
    return digest


def publish(label):
    tag = f'v{label}'
    check(os.environ.get('GITHUB_ACTIONS') == 'true' and os.environ.get('GITHUB_REPOSITORY') == REPO
          and os.environ.get('GITHUB_REF') == f'refs/tags/{tag}', 'Run only on the release tag')
    head = run('git', 'rev-parse', 'HEAD', capture=True)
    ref = api(f'git/ref/tags/{tag}')['object']
    check(ref['type'] == 'tag', 'An annotated tag with the checked input digest is required')
    annotated = api('git/tags/' + ref['sha'])
    check(annotated['object']['type'] == 'commit' and annotated['object']['sha'] == head
          and api('branches/main')['commit']['sha'] == head, 'The tag must point to the current main')
    lines = [s.removeprefix('inputs-sha256: ') for s in annotated['message'].splitlines()
             if s.startswith('inputs-sha256: ')]
    check(len(lines) == 1, 'Missing or duplicate input digest')
    drafts = [r for r in api('releases?per_page=100') if r['draft'] and r['tag_name'] == 'transfer-' + label]
    check(len(drafts) == 1, 'One private transfer draft is required')
    installers, updates = sources(label)
    names = set(installers.values()) | set(updates)
    items = drafts[0]['assets']
    check(len(items) == len(names) and {a['name'] for a in items} == names, 'Unexpected draft contents')
    check(input_digest({a['name']: a['digest'].removeprefix('sha256:') for a in items}) == lines[0],
          'The uploaded assets do not match the approved digest')
    with tempfile.TemporaryDirectory() as workspace:
        build = Path(workspace)
        inputs = build / 'inputs'
        inputs.mkdir()
        for item in items:
            check(0 < item['size'] <= 512 * 1024**2, 'Invalid upload size')
            with (inputs / item['name']).open('xb') as sink:
                subprocess.run(['gh', 'api', f"repos/{REPO}/releases/assets/{item['id']}",
                                '-H', 'Accept: application/octet-stream'], stdout=sink, check=True)
        output = build / 'out'
        prepare(label, inputs, output, expected=lines[0])
        public = sorted((output / 'assets').iterdir())
        run('gh', 'release', 'create', tag, '--repo', REPO, '--verify-tag', '--draft',
            '--title', f'M3WE {label}', '--notes-file', output / 'notes.md', *public)
        for i in range(6):
            pending = [r for r in api('releases?per_page=100') if r['draft'] and r['tag_name'] == tag]
            if len(pending) == 1 and len(pending[0]['assets']) == len(public):
                break
            time.sleep(2)
        check(len(pending) == 1, 'Cannot identify publication draft')
        draft = pending[0]
        hashes = {p.name: 'sha256:' + sha(p) for p in public}
        check(len(draft['assets']) == len(hashes)
              and {a['name']: a['digest'] for a in draft['assets']} == hashes,
              'GitHub did not return the expected release assets')
        check(api(f'git/ref/tags/{tag}')['object'] == ref and api('branches/main')['commit']['sha'] == head,
              'The tag or main changed during publication')
        release = api(f"releases/{draft['id']}", '--method', 'PATCH', '-F', 'draft=false',
                      '-F', 'prerelease=false', '-f', 'make_latest=true')
        check(not release['draft'] and release['tag_name'] == tag, 'Release did not publish')
        print(release['html_url'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    command = parser.add_subparsers(dest='command', required=True)
    make = command.add_parser('prepare', help='Check the eight inputs, create ZIPs and verify signed updates')
    make.add_argument('inputs', type=Path)
    make.add_argument('output', type=Path)
    command.add_parser('publish', help='Publish only the release approved by the annotated tag')
    args = parser.parse_args()
    current = run('node', 'deploy/release.mjs', 'label', capture=True)
    if args.command == 'prepare':
        prepare(current, args.inputs.resolve(), args.output.resolve())
    else:
        publish(current)
