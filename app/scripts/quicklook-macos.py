"""Build Finder-only app extensions with Xcode's Sign to Run Locally setting."""
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile


def plist(path, data):
    path.write_bytes(plistlib.dumps(data))


def build(app, temp):
    # Generate a minimal project in the build directory. There is no development
    # team or provisioning profile and no GUI-generated per-user workspace.
    info = plistlib.loads((app / 'Info.plist').read_bytes())
    uti = info['UTExportedTypeDeclarations'][0]['UTTypeIdentifier']
    project = temp / 'Finder.xcodeproj'
    project.mkdir()
    shutil.copyfile(Path(__file__).resolve().parents[1] / 'src/macos/quicklook.m', temp / 'quicklook.m')
    plist(temp / 'Finder.entitlements', {'com.apple.security.app-sandbox': True})
    objects = {}

    def obj(isa, **kw):
        key = f'{len(objects)+1:024X}'
        objects[key] = dict(isa=isa, **kw)
        return key

    def config(**kwargs):
        release = obj('XCBuildConfiguration', name='Release', buildSettings=kwargs)
        return obj('XCConfigurationList', buildConfigurations=[release],
                   defaultConfigurationIsVisible='0', defaultConfigurationName='Release')

    shared = config(SDKROOT='macosx', DISABLE_MANUAL_TARGET_ORDER_BUILD_WARNING='YES', MACOSX_DEPLOYMENT_TARGET=info['LSMinimumSystemVersion'],
                    ARCHS='arm64', CLANG_ENABLE_OBJC_ARC='YES', GCC_OPTIMIZATION_LEVEL='s',
                    CLANG_ENABLE_MODULES='YES', GCC_GENERATE_DEBUGGING_SYMBOLS='NO',
                    CODE_SIGN_STYLE='Automatic', CODE_SIGN_IDENTITY='-', DEVELOPMENT_TEAM='',
                    APPLICATION_EXTENSION_API_ONLY='YES', ENABLE_APP_SANDBOX='YES',
                    CODE_SIGN_ENTITLEMENTS='Finder.entitlements', CODE_SIGN_INJECT_BASE_ENTITLEMENTS='NO',
                    OTHER_LDFLAGS=['-framework','Foundation','-framework','Quartz','-framework','ImageIO',
                                   '-framework','CoreGraphics','-framework','QuickLookThumbnailing',
                                   '-framework','UniformTypeIdentifiers','-lz'])
    source = obj('PBXFileReference', lastKnownFileType='sourcecode.c.objc', path='quicklook.m', sourceTree='<group>')
    targets = []
    products = []
    for label in ('Thumbnail', 'Preview'):
        role = label.lower()
        name = 'M3WE'+label
        attrs = dict(QLSupportedContentTypes=[uti])
        if role == 'preview':
            attrs.update(QLIsDataBasedPreview=True, QLSupportsSearchableItems=False)
        else:
            attrs.update(QLThumbnailMinimumDimension=0)
        meta = {k:info[k] for k in ('CFBundleVersion','CFBundleShortVersionString','LSMinimumSystemVersion',
                                    'CFBundleDevelopmentRegion','CFBundleInfoDictionaryVersion')}
        identifier = info['CFBundleIdentifier']+'.'+role
        meta.update(CFBundleName=name, CFBundleExecutable=name, CFBundleDisplayName='M3WE '+label,
                    CFBundleIdentifier=identifier, CFBundlePackageType='XPC!',
                    NSExtension=dict(NSExtensionAttributes=attrs, NSExtensionPrincipalClass=name,
                                     NSExtensionPointIdentifier='com.apple.quicklook.'+role))
        plist(temp / (name+'.plist'), meta)
        settings = config(PRODUCT_NAME=name, PRODUCT_BUNDLE_IDENTIFIER=identifier,
                          INFOPLIST_FILE=name+'.plist', GCC_PREPROCESSOR_DEFINITIONS=['M3WE_'+label.upper()+'=1'])
        target = obj('PBXFileReference', explicitFileType='wrapper.app-extension', path=name+'.appex',
                     sourceTree='BUILT_PRODUCTS_DIR')
        products.append(target)
        compile_file = obj('PBXBuildFile', fileRef=source)
        phase = obj('PBXSourcesBuildPhase', buildActionMask='2147483647', files=[compile_file],
                    runOnlyForDeploymentPostprocessing='0')
        targets.append(obj('PBXNativeTarget', name=name, productName=name, productReference=target,
                           productType='com.apple.product-type.app-extension', buildConfigurationList=settings,
                           buildPhases=[phase], buildRules=[], dependencies=[]))
    group = obj('PBXGroup', children=products, name='Products', sourceTree='<group>')
    main = obj('PBXGroup', children=[source, group], sourceTree='<group>')
    root = obj('PBXProject', mainGroup=main, productRefGroup=group, targets=targets,
               buildConfigurationList=shared, compatibilityVersion='Xcode 14.0',
               developmentRegion='ja', knownRegions=['ja','en'], projectDirPath='', projectRoot='')
    plist(project / 'project.pbxproj', dict(archiveVersion='1', objectVersion='56', classes={},
                                           objects=objects, rootObject=root))
    output = temp / 'output'
    subprocess.run(['xcodebuild','-quiet','-project',str(project),'-alltargets','-configuration','Release',
                    'CODE_SIGN_IDENTITY=-','DEVELOPMENT_TEAM=','PROVISIONING_PROFILE_SPECIFIER=',
                    f'CONFIGURATION_BUILD_DIR={output}', f'OBJROOT={temp}/objects', f'SYMROOT={temp}/products',
                    f'CLANG_MODULE_CACHE_PATH={temp}/modules',f'MODULE_CACHE_DIR={temp}/modules', 'build'], cwd=temp, check=True)
    for name in ('M3WEThumbnail.appex', 'M3WEPreview.appex'):
        product = output / name
        # Only an anonymous local build with the App Sandbox entitlement may
        # enter the product. Never invoke a separate signing step.
        check = subprocess.run(['codesign','--display','--verbose=4','--entitlements','-','--xml',str(product)],
                               check=True, capture_output=True)
        meta = check.stderr.decode().splitlines()
        rights = plistlib.loads(check.stdout)
        if ('Signature=adhoc' not in meta or 'TeamIdentifier=not set' not in meta or
                any(line.startswith('Authority=') for line in meta) or
                rights != {'com.apple.security.app-sandbox': True}):
            print('Sandbox checks:', 'Signature=adhoc' in meta, 'TeamIdentifier=not set' in meta,
                  not any(line.startswith('Authority=') for line in meta), list(rights))
            raise SystemExit('Unexpected extension identity or entitlements for '+name)
        subprocess.run(['codesign','--verify','--strict',str(product)],check=True)
        shutil.copytree(product, app / 'PlugIns' / name)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='m3we-ql.') as directory:
        build(Path(sys.argv[1]).resolve(), Path(directory).resolve())
