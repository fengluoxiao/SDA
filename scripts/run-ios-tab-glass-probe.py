"""Run UIKit tab taps/drags independently of the player and React renderer.

This is a separate investigation, never part of device IPA packaging. The probe
uses production interaction code and the installed screens stale-state predicate.
Its main-thread timing is diagnostic data, not installed-device FPS validation.
"""
from pathlib import Path
import json,plistlib,subprocess,sys,time,signal,xml.etree.ElementTree as ET

root=Path(__file__).resolve().parents[1]
out=root/'probe-artifacts';out.mkdir(exist_ok=True)
work=out/'project';work.mkdir(exist_ok=True)
def run(*args,**kw):
    return subprocess.run(list(map(str,args)),check=True,text=True,capture_output=True,**kw)
js="""const fs=require('fs'),path=require('path'),a=require('./scripts/patch-ios-tab-accessory.cjs'),p=require('./scripts/patch-ios-tab-interaction.cjs');a.patchIOSTabAccessory(path.resolve('apps/mobile'));p.patchIOSTabInteraction(path.resolve('apps/mobile'));const r=path.dirname(require.resolve('react-native-screens/package.json'));process.stdout.write(JSON.stringify({observer:p.observer,host:fs.readFileSync(path.join(r,p.relative),'utf8'),controller:fs.readFileSync(path.join(r,'ios/tabs/host/RNSTabBarController.mm'),'utf8')}));"""
native=json.loads(run('node','-e',js,cwd=root).stdout)
def method(text,anchor):
    start=text.index(anchor);opening=text.index('{',start);end=opening+1;depth=1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]
visibility=method(native['host'],'- (void)applyBottomAccessoryVisibility API_AVAILABLE')
visibility=visibility.replace('if (_sdaTabBarTouchObserver.active)', 'if (_gateEnabled && _sdaTabBarTouchObserver.active)')
visibility=visibility.replace('if (_sdaTabBarTouchObserver == nil &&', 'if (_gateEnabled && _sdaTabBarTouchObserver == nil &&')
visibility=visibility.replace('  [_controller setBottomAccessory:nextAccessory animated:YES];','  if (_sdaTabBarTouchObserver.active) ++_writesDuringTouch;\n  [_controller setBottomAccessory:nextAccessory animated:YES];\n  [self report:@"accessory-set"];')
predicate=method(native['controller'],'- (BOOL)isNavigationStateUpdateStale:')
source=(root/'scripts/ios-tab-glass-probe/Probe.mm').read_text()
source=source.replace('/* OBSERVER */',native['observer']).replace('/* STALE_PREDICATE */',predicate).replace('/* VISIBILITY_METHOD */',visibility)
(work/'Probe.mm').write_text(source)
(work/'ProbeTests.swift').write_bytes((root/'scripts/ios-tab-glass-probe/ProbeTests.swift').read_bytes())
info={'CFBundleIdentifier':'$(PRODUCT_BUNDLE_IDENTIFIER)','CFBundleExecutable':'$(EXECUTABLE_NAME)','CFBundleName':'$(PRODUCT_NAME)','CFBundlePackageType':'APPL','CFBundleVersion':'1','CFBundleShortVersionString':'1.0','UILaunchScreen':{},'CADisableMinimumFrameDurationOnPhone':True,'UIApplicationSceneManifest':{'UIApplicationSupportsMultipleScenes':False,'UISceneConfigurations':{'UIWindowSceneSessionRoleApplication':[{'UISceneConfigurationName':'Default','UISceneDelegateClassName':'ProbeScene'}]}},'UISupportedInterfaceOrientations':['UIInterfaceOrientationPortrait']}
with (work/'Info.plist').open('wb') as f:plistlib.dump(info,f)
objects={};counter=0
def obj(isa,**fields):
    global counter
    counter+=1;key=f'{counter:024X}';objects[key]={'isa':isa,**fields};return key
main=obj('PBXFileReference',lastKnownFileType='sourcecode.cpp.objcpp',path='Probe.mm',sourceTree='<group>')
test=obj('PBXFileReference',lastKnownFileType='sourcecode.swift',path='ProbeTests.swift',sourceTree='<group>')
app_product=obj('PBXFileReference',explicitFileType='wrapper.application',path='TabProbe.app',sourceTree='BUILT_PRODUCTS_DIR')
test_product=obj('PBXFileReference',explicitFileType='wrapper.cfbundle',path='TabProbeUITests.xctest',sourceTree='BUILT_PRODUCTS_DIR')
products=obj('PBXGroup',children=[app_product,test_product],name='Products',sourceTree='<group>')
group=obj('PBXGroup',children=[main,test,products],sourceTree='<group>')
def configs(settings):
    base={'SDKROOT':'iphonesimulator','IPHONEOS_DEPLOYMENT_TARGET':'26.0','CLANG_ENABLE_MODULES':'YES','CLANG_ENABLE_OBJC_ARC':'YES','CLANG_CXX_LANGUAGE_STANDARD':'c++20','SWIFT_VERSION':'5.0','SWIFT_OPTIMIZATION_LEVEL':'-O','TARGETED_DEVICE_FAMILY':'1','CODE_SIGNING_ALLOWED':'NO','ENABLE_USER_SCRIPT_SANDBOXING':'NO','OTHER_LDFLAGS':['$(inherited)','-framework','UIKit','-framework','Foundation','-framework','QuartzCore']}
    entries=[obj('XCBuildConfiguration',buildSettings={**base,**settings},name=n) for n in ['Debug','Release']]
    return obj('XCConfigurationList',buildConfigurations=entries,defaultConfigurationIsVisible=0,defaultConfigurationName='Release')
def phases(file):
    build=obj('PBXBuildFile',fileRef=file)
    return [obj('PBXSourcesBuildPhase',buildActionMask=2147483647,files=[build],runOnlyForDeploymentPostprocessing=0),obj('PBXFrameworksBuildPhase',buildActionMask=2147483647,files=[],runOnlyForDeploymentPostprocessing=0),obj('PBXResourcesBuildPhase',buildActionMask=2147483647,files=[],runOnlyForDeploymentPostprocessing=0)]
app=obj('PBXNativeTarget',name='TabProbe',productName='TabProbe',productType='com.apple.product-type.application',productReference=app_product,buildConfigurationList=configs({'PRODUCT_BUNDLE_IDENTIFIER':'app.sda.tabprobe','PRODUCT_NAME':'$(TARGET_NAME)','INFOPLIST_FILE':'Info.plist'}),buildPhases=phases(main),buildRules=[],dependencies=[])
dependency=obj('PBXTargetDependency',target=app)
tests=obj('PBXNativeTarget',name='TabProbeUITests',productName='TabProbeUITests',productType='com.apple.product-type.bundle.ui-testing',productReference=test_product,buildConfigurationList=configs({'PRODUCT_BUNDLE_IDENTIFIER':'app.sda.tabprobe.tests','PRODUCT_NAME':'$(TARGET_NAME)','GENERATE_INFOPLIST_FILE':'YES','TEST_TARGET_NAME':'TabProbe'}),buildPhases=phases(test),buildRules=[],dependencies=[dependency])
project=obj('PBXProject',attributes={'LastUpgradeCheck':'2710','TargetAttributes':{tests:{'TestTargetID':app}}},buildConfigurationList=configs({}),compatibilityVersion='Xcode 14.0',developmentRegion='en',hasScannedForEncodings=0,knownRegions=['en','Base'],mainGroup=group,productRefGroup=products,projectDirPath='',projectRoot='',targets=[app,tests])
project_dir=work/'TabProbe.xcodeproj';project_dir.mkdir(exist_ok=True)
with (project_dir/'project.pbxproj').open('wb') as f:plistlib.dump({'archiveVersion':'1','classes':{},'objectVersion':'56','objects':objects,'rootObject':project},f)
scheme=ET.Element('Scheme',LastUpgradeVersion='2710',version='1.3')
def reference(parent,target,name,product):ET.SubElement(parent,'BuildableReference',BuildableIdentifier='primary',BlueprintIdentifier=target,BuildableName=product,BlueprintName=name,ReferencedContainer='container:TabProbe.xcodeproj')
build=ET.SubElement(scheme,'BuildAction',parallelizeBuildables='YES',buildImplicitDependencies='YES');entries=ET.SubElement(build,'BuildActionEntries')
for target,name,product in [(app,'TabProbe','TabProbe.app'),(tests,'TabProbeUITests','TabProbeUITests.xctest')]:
    entry=ET.SubElement(entries,'BuildActionEntry',buildForTesting='YES',buildForRunning='YES',buildForProfiling='NO',buildForArchiving='NO',buildForAnalyzing='NO');reference(entry,target,name,product)
action=ET.SubElement(scheme,'TestAction',buildConfiguration='Release',selectedDebuggerIdentifier='Xcode.DebuggerFoundation.Debugger.LLDB',selectedLauncherIdentifier='Xcode.IDEFoundation.Launcher.LLDB',shouldUseLaunchSchemeArgsEnv='YES');testables=ET.SubElement(action,'Testables');testable=ET.SubElement(testables,'TestableReference',skipped='NO');reference(testable,tests,'TabProbeUITests','TabProbeUITests.xctest')
schemes=project_dir/'xcshareddata/xcschemes';schemes.mkdir(parents=True,exist_ok=True);ET.ElementTree(scheme).write(schemes/'TabProbe.xcscheme',encoding='utf-8',xml_declaration=True)
runtime_data=json.loads(run('xcrun','simctl','list','runtimes','-j').stdout)
(out/'runtimes.json').write_text(json.dumps(runtime_data,indent=2))
runtimes=[x for x in runtime_data['runtimes'] if x.get('isAvailable') and 'iOS' in x['name'] and int(x['version'].split('.')[0])>=26]
assert runtimes,'No available iOS 26+ simulator runtime'
sdk_version=run('xcrun','--sdk','iphonesimulator','--show-sdk-version').stdout.strip()
sdk_tuple=tuple(map(int,sdk_version.split('.')))
compatible=[x for x in runtimes if int(x['version'].split('.')[0])==sdk_tuple[0] and tuple(map(int,x['version'].split('.')))<=sdk_tuple]
assert compatible,'No available simulator runtime compatible with this Xcode SDK'
# The 27.1 image also includes a Duo-only runtime: that device renders a side
# toolbar and cannot exercise the user's portrait bottom tab bar.
portrait=[x for x in compatible if any(t['name'].startswith('iPhone') and 'Duo' not in t['name'] for t in x.get('supportedDeviceTypes',[]))]
assert portrait,'No compatible ordinary iPhone runtime for the bottom tab probe'
matching=[x for x in portrait if x['version']==sdk_version]
runtime=max(matching or portrait,key=lambda x:tuple(map(int,x['version'].split('.'))))
devices=json.loads(run('xcrun','simctl','list','devicetypes','-j').stdout)['devicetypes']
phones=[x for x in devices if x['name'].startswith('iPhone')]
phones.sort(key=lambda x:(x['name'] not in ['iPhone 17 Pro','iPhone 17','iPhone 17 Pro Max'],x['name']))
udid=None
for device in phones:
    attempt=subprocess.run(['xcrun','simctl','create','SDA-Tab-Glass-Probe',device['identifier'],runtime['identifier']],capture_output=True,text=True)
    if attempt.returncode==0:udid=attempt.stdout.strip();break
assert udid,'No compatible iPhone simulator device'
(out/'simulator.json').write_text(json.dumps({'udid':udid,'sdkVersion':sdk_version,'runtime':runtime,'device':device},indent=2))
try:
    # Compile before booting so SDK errors are visible independently of boot health.
    build_log=out/'xcode-build.log'
    common=['xcodebuild','-project',str(project_dir),'-scheme','TabProbe','-configuration','Release','-derivedDataPath',str(out/'DerivedData'),'CODE_SIGNING_ALLOWED=NO','ARCHS=arm64']
    with build_log.open('w') as f:
        build=subprocess.run([*common,'build-for-testing','-destination','generic/platform=iOS Simulator'],stdout=f,stderr=subprocess.STDOUT,timeout=300)
    if build.returncode:
        print('\n'.join(build_log.read_text().splitlines()[-60:]));raise SystemExit(build.returncode)
    run('xcrun','simctl','boot',udid)
    with (out/'simulator-boot.log').open('w') as f:
        subprocess.run(['xcrun','simctl','bootstatus',udid,'-b'],stdout=f,stderr=subprocess.STDOUT,check=True,timeout=360)
    log=out/'xcode-probe.log'
    with (out/'video-capture.log').open('w') as capture_log:
        recording=subprocess.Popen(['xcrun','simctl','io',udid,'recordVideo','--codec=h264',str(out/'native-tab-interactions.mp4')],stdout=capture_log,stderr=subprocess.STDOUT)
        try:
            with log.open('w') as f:
                result=subprocess.run([*common,'test-without-building','-parallel-testing-enabled','NO','-destination','id='+udid,'-resultBundlePath',str(out/'results.xcresult')],stdout=f,stderr=subprocess.STDOUT,timeout=900)
        finally:
            if recording.poll() is None:
                recording.send_signal(signal.SIGINT)
                try:recording.wait(timeout=20)
                except subprocess.TimeoutExpired:recording.kill();recording.wait()
    print('\n'.join(log.read_text().splitlines()[-45:]))
    subprocess.run(['xcrun','xcresulttool','export','attachments','--path',str(out/'results.xcresult'),'--output-path',str(out/'screenshots')],capture_output=True,text=True)
    try:
        container=Path(run('xcrun','simctl','get_app_container',udid,'app.sda.tabprobe','data').stdout.strip())
        for report in (container/'Documents').glob('probe-*.json'):
            (out/report.name).write_bytes(report.read_bytes())
    except Exception as error:print('Probe report unavailable:',type(error).__name__)
    if result.returncode:raise SystemExit(result.returncode)
finally:
    subprocess.run(['xcrun','simctl','shutdown',udid],capture_output=True)
    subprocess.run(['xcrun','simctl','delete',udid],capture_output=True)
