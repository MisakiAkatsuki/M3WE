"""Build per-user Apple silicon packages without installing them."""
import hashlib
import json
import plistlib
from pathlib import Path
import shutil
import sys
import tempfile
from xml.etree import ElementTree as ET

from ae_payload import MODULES, RELEASE, ROOT, output, require, run

TEXT = {
    'editor': ('M3WE editor', 'M3WE 本体'),
    'editorInfo': ('Install M3WE in your Applications folder.', 'ホームの「アプリケーション」に M3WE をインストールします。'),
    'M3WE': ('M3WE Link — Open M3WE projects', 'M3WE Link — M3WE 作品の読み込み'),
    'M3WEInfo': ('Use M3WE projects in After Effects. Close After Effects first.',
                 'After Effects で M3WE 作品を開けます。先に After Effects を終了してください。'),
    'MMD': ('MMD Link — Import PMM and read or write VMD', 'MMD Link — PMM の読み込みと VMD の読み書き'),
    'MMDInfo': ('Close After Effects first. MMD Link includes its own renderer and works without M3WE.',
                '先に After Effects を終了してください。描画プログラムを内蔵しているため、M3WE 本体は不要です。'),
}
MEDIA = Path('Library/Application Support/Adobe/Common/Plug-ins/7.0/MediaCore')


def localization(resources):
    for i, language in enumerate(('en', 'ja')):
        directory = resources / (language + '.lproj')
        directory.mkdir(parents=True)
        strings = ''.join(f'"{pair[0]}" = "{pair[i]}";\n' for pair in TEXT.values())
        (directory / 'Localizable.strings').write_text(strings, encoding='utf-16')


def distribution(products, version):
    full = 'editor' in products
    doc = ET.Element('installer-gui-script', minSpecVersion='2')
    ET.SubElement(doc, 'title').text = 'M3WE' if full else 'MMD Link'
    ET.SubElement(doc, 'domains', enable_anywhere='false', enable_currentUserHome='true', enable_localSystem='false')
    ET.SubElement(doc, 'options', customize='always', hostArchitectures='arm64',
                  **{'allow-external-scripts': 'false', 'require-scripts': 'true'})
    check = ET.SubElement(doc, 'volume-check')
    ET.SubElement(ET.SubElement(check, 'allowed-os-versions'), 'os-version', min='13.0')
    # start_selected is a literal boolean. Hidden packages must also be inactive.
    ae = ' || '.join(f"system.files.fileExistsAtPath('/Applications/Adobe After Effects {year}/Adobe After Effects {year}.app')"
                     for year in range(2025, 2031))
    outline = ET.SubElement(doc, 'choices-outline')
    for key in products:
        ET.SubElement(outline, 'line', choice=key)
        required = key == 'editor' or not full
        choice = ET.SubElement(doc, 'choice', id=key, title=TEXT[key][0], description=TEXT[key+'Info'][0],
                               start_enabled='false' if required else 'true',
                               start_selected='true' if required or key == 'M3WE' else 'false')
        identifier = 'studio.m3we.pkg.' + key.lower()
        ET.SubElement(choice, 'pkg-ref', id=identifier)
        ref = ET.SubElement(doc, 'pkg-ref', id=identifier, version=version)
        ref.text = key+'.pkg'
        if not required:
            choice.set('visible', ae)
            ref.set('active', ae)
    return ET.ElementTree(doc)


def component(work, key, version):
    root = work / ('root-' + key)
    if key == 'editor':
        app = RELEASE / 'bundle/macos/M3WE.app'
        info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
        require(info['CFBundleVersion'] == version, 'Wrong app version')
        shutil.copytree(app, root / 'Applications/M3WE.app')
    else:
        module = MODULES[key]
        dest = root / MEDIA / module
        for name in [module, key+' Link']:
            bundle = name+'.plugin'
            src = RELEASE / 'AfterEffects' / module / bundle
            require(plistlib.loads((src / 'Contents/Info.plist').read_bytes())['CFBundleVersion'] == version,
                    'Wrong plug-in version')
            shutil.copytree(src, dest / bundle)
        shutil.copyfile(ROOT / 'LICENSE', dest / 'LICENSE')
        shutil.copyfile(ROOT / 'docs/ae-notices.md', dest / 'AE-NOTICES.md')
        shutil.copyfile(RELEASE / 'bundle/macos/M3WE.app/Contents/Resources/THIRD_PARTY_NOTICES.txt',
                        dest / 'THIRD_PARTY_NOTICES.txt')
    run('python3', 'app/scripts/check-macos.py', root)
    # Do not let Installer relocate a bundle over a different copy.
    source = work / (key+'.plist')
    run('pkgbuild', '--analyze', '--root', root, source)
    items = plistlib.loads(source.read_bytes())
    for item in items:
        item['BundleIsRelocatable'] = False
        item['BundleIsVersionChecked'] = True
    source.write_bytes(plistlib.dumps(items))
    run('pkgbuild', '--root', root, '--component-plist', source, '--install-location', '/',
        '--identifier', 'studio.m3we.pkg.'+key.lower(), '--version', version, work/(key+'.pkg'))


def main():
    require(sys.platform == 'darwin', 'Run on macOS.')
    version = json.loads((ROOT/'app/tauri.conf.json').read_text())['version']
    label = output('node', 'deploy/release.mjs', 'label')
    dest = RELEASE / 'bundle/full'
    dest.mkdir(exist_ok=False)
    files = []
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        resources = work / 'Resources'
        localization(resources)
        for file in resources.glob('*.lproj/*.strings'):
            run('plutil', '-lint', file)
        products = ('editor', 'M3WE', 'MMD')
        for key in products:
            component(work, key, version)
        for title, selected in [('M3WE', products), ('MMDLink', ('MMD',))]:
            xml = work / 'Distribution.xml'
            distribution(selected, version).write(xml, encoding='utf-8', xml_declaration=True)
            pkg = dest / f'{title}_{label}_arm64.pkg'
            run('productbuild', '--distribution', xml, '--resources', resources, '--package-path', work, pkg)
            run('/usr/sbin/installer', '-showChoicesXML', '-pkg', pkg, '-target', 'CurrentUserHomeDirectory')
            files.append(hashlib.sha256(pkg.read_bytes()).hexdigest()+'  '+pkg.name+'\n')
    (dest / 'SHA256SUMS').write_text(''.join(files), encoding='ascii')


if __name__ == '__main__':
    main()
