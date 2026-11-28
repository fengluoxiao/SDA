import {test} from 'node:test';
import assert from 'node:assert/strict';
import {build} from 'esbuild';
import {readFileSync} from 'node:fs';
const result=await build({entryPoints:['apps/mobile/src/ios-platform-version.ts'],bundle:true,platform:'node',format:'esm',write:false});
const {iosMajorVersion,supportsIOSGlass}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));
for(const [version,major]of[[26,26],['26',26],['26.1',26],['26.2.1',26],['27.0.1',27],[' 27.1.2 ',27],['25.7.1',25],['',0],['unknown',0],[NaN,0],[Infinity,0],[undefined,0],['26abc',0]])test('iOS capability parses '+String(version)+' without losing patch versions',()=>{assert.equal(iosMajorVersion(version),major);assert.equal(supportsIOSGlass('ios',version),major>=26);assert.equal(supportsIOSGlass('android',version),false);});
const bundles={};for(const file of['IOSMetadataSheet','IOSNativeSettings'])bundles[file]=(await build({entryPoints:['apps/mobile/src/'+file+'.tsx'],bundle:true,platform:'node',format:'cjs',write:false,packages:'external',plugins:[{name:'isolate-native-controls',setup(b){b.onResolve({filter:/^\./},args=>args.kind==='entry-point'||args.path==='./ios-platform-version'?undefined:{path:args.path,external:true});}}]})).outputFiles[0].text;
function render(file,version,run){
 const previous=globalThis.expo;globalThis.expo={getViewConfig:()=>({})};
 try{const module={exports:{}},React={createElement:(type,props,...children)=>({type,props:{...props,children}}),useState:()=>[false,()=>{}],useEffect(){}};
 const native={Platform:{OS:'ios',Version:version},View:'RNView',Text:'RNText',Modal:'RNModal',Pressable:'Pressable',PlatformColor:x=>x,StyleSheet:{create:x=>x},Alert:{alert(){}}};
 const ui={Host:'SwiftUIHost',Button:'SwiftUIButton',Text:'SwiftUIText',Image:'SwiftUIImage',Menu:'SwiftUIMenu',Picker:'SwiftUIPicker'};
 const modifiers=new Proxy({},{get:(_,name)=>(...args)=>({name,args})});
 new Function('require','module','exports',bundles[file])(name=>{
  if(name==='react')return React;if(name==='react-native')return native;if(name==='@expo/ui/swift-ui/modifiers')return modifiers;if(name==='./IOSSystemTabs')return{swiftUI:ui};if(name==='./IOSNativePage')return{hasNativePageHeader:false,IOSNativePage:'NativePage'};
  if(name==='./spatial-head-indicator')return{spatialHeadIndicator:()=>({label:'空间音频',symbol:'person.crop.circle',poseDegrees:0,active:false,color:'#7799CC'})};
  if(name==='./app-theme')return{CHARACTER_THEMES:[],useAppTheme:()=>({accent:'#7799CC'}),validTheme:()=>true};if(name==='./navigation-preferences')return{};if(name.endsWith('.json'))return{};return{};
 },module,module.exports);return run(module.exports);
 }finally{globalThis.expo=previous;}
}
const modifier=(node,name)=>node.props.modifiers.find(m=>m.name===name)?.args[0];
for(const version of['26.2.1','27.0.1']){
 test('Done text and capsule use one native layout on iOS '+version,()=>render('IOSMetadataSheet',version,api=>{let closed=0;const host=api.IOSMetadataDoneButton({onPress:()=>closed++,theme:'light',accent:'#7799CC'});assert.equal(host.type,'SwiftUIHost');assert.equal(host.props.ignoreSafeArea,'container');assert.equal(host.props.alignment,'center');const button=host.props.children[0],label=button.props.children[0];assert.equal(button.type,'SwiftUIButton');assert.equal(modifier(button,'buttonStyle'),'glass');assert.equal(modifier(button,'frame').alignment,'center');assert.equal(label.type,'SwiftUIText');assert.deepEqual(label.props.children,['完成']);assert.equal(modifier(label,'foregroundColor'),'#7799CC');assert.equal(modifier(label,'frame').alignment,'center');assert.equal(modifier(label,'opacity'),undefined);button.props.onPress();assert.equal(closed,1);assert(!JSON.stringify(host).includes('RNText'));}));
 test('both header actions retain native Liquid Glass on iOS '+version,()=>render('IOSNativeSettings',version,api=>{let opened=0;const settings=api.IOSSettingsButton({onPress:()=>opened++}),head=api.IOSHeadTrackingButton({enabled:false,disabled:false,accent:'#7799CC',onSelect(){}});for(const host of[settings,head]){assert.equal(host.props.ignoreSafeArea,'container');assert.equal(host.props.alignment,'center');const control=host.props.children[0];assert.equal(modifier(control,'buttonStyle'),'glass');assert.equal(modifier(control,'buttonBorderShape'),'circle');assert.deepEqual(host.props.style.width,44);}settings.props.children[0].props.onPress();assert.equal(opened,1);}));
}
test('older iOS keeps its supported native bordered control',()=>render('IOSMetadataSheet','25.7.1',api=>{const host=api.IOSMetadataDoneButton({onPress(){},theme:'light',accent:'#7799CC'});assert.equal(modifier(host.props.children[0],'buttonStyle'),'bordered');}));
test('glass capability gates share the version parser instead of Number on dotted strings',()=>{for(const file of['IOSMetadataSheet','IOSMiniPlayerBackdrop','IOSNativeSettings','IOSUIKitTabs','IOSVerticalTabBar','SideNavigationRail']){const text=readFileSync('apps/mobile/src/'+file+'.tsx','utf8');assert(!text.includes('Number(Platform.Version)'));assert(text.includes('supportsIOSGlass'));}const player=readFileSync('apps/mobile/src/IOSPlayer.tsx','utf8');assert.match(player,/standaloneMiniGlass = sideNavigationActive \|\| supportsIOSGlass/);assert.match(player,/!environment && standaloneMiniGlass && <IOSMiniPlayerBackdrop/);});

test('the shared native Done button supports custom accessibility and blocks saving-time presses',()=>render('IOSMetadataSheet','26.2.1',api=>{
 let closed=0;const host=api.IOSMetadataDoneButton({onPress:()=>closed++,theme:'dark',accent:'#7799CC',accessibilityLabel:'关闭信息面板',disabled:true});
 const button=host.props.children[0];assert.equal(modifier(button,'accessibilityLabel'),'关闭信息面板');assert.equal(modifier(button,'disabled'),true);
 button.props.onPress();assert.equal(closed,0);
}));

test('fullscreen reuses the actual settings glass control with only its icon and accessible action changed',()=>render('IOSNativeSettings','26.2.1',api=>{
 const settings=api.IOSSettingsButton({onPress(){}});let called=0;
 for(const symbol of ['arrow.up.left.and.arrow.down.right','arrow.down.right.and.arrow.up.left']){
  const full=api.IOSGlassIconButton({symbol,label:'空间全屏',onPress:()=>called++});
  assert.deepEqual(full.props.style,settings.props.style);const button=full.props.children[0];
  assert.equal(modifier(button,'buttonStyle'),modifier(settings.props.children[0],'buttonStyle'));assert.equal(modifier(button,'buttonBorderShape'),'circle');
  assert.equal(button.props.children[0].props.systemName,symbol);button.props.onPress();
 }assert.equal(called,2);
}));
const androidGlassBundle=(await build({entryPoints:['apps/mobile/src/AndroidGlassSettingsButton.tsx'],bundle:true,platform:'node',format:'cjs',write:false,external:['*']})).outputFiles[0].text;
test('Android fullscreen uses the same SdaAndroidChrome LiquidButton lane as settings',()=>{
 const previous=globalThis.expo;globalThis.expo={modules:{SdaAndroidChrome:{}}};
 try{const module={exports:{}},React={createElement:(type,props,...children)=>({type,props:{...props,children}})};
 new Function('require','module','exports',androidGlassBundle)(name=>name==='react'?React:name==='react-native'?{Platform:{OS:'android'},useColorScheme:()=> 'light'}:name==='expo'?{requireNativeView:()=> 'SdaAndroidChrome'}:{spatialHeadIndicator:()=>({active:false,tracking:false,poseDegrees:0})},module,module.exports);
 let pressed=0;const button=module.exports.AndroidGlassSettingsButton({fullscreen:true,expanded:true,onPress:()=>pressed++});
 assert.equal(button.type,'SdaAndroidChrome');assert.equal(button.props.settingsButton,true);assert.equal(button.props.fullscreenButton,true);assert.equal(button.props.fullscreenActive,true);assert.equal(button.props.style.width,44);button.props.onExpand();assert.equal(pressed,1);
 const kotlin=readFileSync('apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt','utf8');assert.match(kotlin,/Prop\("fullscreenButton"\)/);assert.match(kotlin,/Icons.Default.FullscreenExit/);assert.match(kotlin,/LiquidButton\(onClick/);
 }finally{globalThis.expo=previous;}
});

test('lyric glyphs shrink inside the unchanged native settings glass button',()=>render('IOSNativeSettings','26.2.1',api=>{
 const host=api.IOSGlassIconButton({symbol:'text.bubble',label:'罗马音',value:'关闭',selected:false,iconSize:16,onPress(){}});
 assert.equal(host.props.style.width,44);assert.equal(host.props.style.height,44);
 const button=host.props.children[0],image=button.props.children[0];
 assert.equal(modifier(button,'buttonStyle'),'glass');assert.equal(modifier(button,'buttonBorderShape'),'circle');
 assert.equal(image.props.systemName,'text.bubble');assert.equal(image.props.size,16);
 assert.deepEqual(modifier(image,'frame'),{width:22,height:22});assert.equal(modifier(button,'accessibilityValue'),'关闭');
 let presses=0;const disabled=api.IOSGlassIconButton({symbol:'translate',label:'翻译',iconSize:16,disabled:true,onPress:()=>presses++});
 disabled.props.children[0].props.onPress();assert.equal(presses,0);
}));

test('Android lyric actions forward text-bubble glyphs and toggle state through the existing glass view',()=>{
 const previous=globalThis.expo;globalThis.expo={modules:{SdaAndroidChrome:{}}};
 try{const module={exports:{}},React={createElement:(type,props,...children)=>({type,props:{...props,children}})};
 new Function('require','module','exports',androidGlassBundle)(name=>name==='react'?React:name==='react-native'?{Platform:{OS:'android'},useColorScheme:()=> 'dark'}:name==='expo'?{requireNativeView:()=> 'SdaAndroidChrome'}:{spatialHeadIndicator:()=>({active:false,tracking:false,poseDegrees:0})},module,module.exports);
 let called=0;const button=module.exports.AndroidGlassSettingsButton({symbol:'text.bubble',iconSize:16,selected:false,accessibilityLabel:'罗马音，关闭',onPress:()=>called++});
 assert.equal(button.type,'SdaAndroidChrome');assert.equal(button.props.settingsButton,true);assert.equal(button.props.actionSymbol,'text.bubble');assert.equal(button.props.actionIconSize,16);assert.equal(button.props.actionSelected,false);assert.equal(button.props.actionLabel,'罗马音，关闭');assert.equal(button.props.style.width,44);assert.equal(button.props.style.height,44);button.props.onExpand();assert.equal(called,1);
 const kotlin=readFileSync('apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt','utf8');
 assert.match(kotlin,/"text.bubble" -> Icons.Outlined.Chat/);assert.match(kotlin,/actionIconSize.dp/);assert.match(kotlin,/actionSelected/);
 }finally{globalThis.expo=previous;}
});
