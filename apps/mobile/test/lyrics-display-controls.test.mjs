import assert from "node:assert/strict";
import test from "node:test";
import {build} from "esbuild";
const compiled=(await build({entryPoints:["apps/mobile/src/LyricsDisplayControls.tsx"],bundle:true,platform:"node",format:"cjs",external:["*"],write:false})).outputFiles[0].text;
const React={createElement:(type,props,...children)=>({type,props:{...props,children}})};
function fixture(os="ios",version="26.2",nativeControls=false){
 const state={lyricsShowRomanization:true,lyricsShowTranslation:true},calls=[];
 const preferences={...state,setLyricsRomanization:value=>{preferences.lyricsShowRomanization=value;calls.push(["romanization",value]);},setLyricsTranslation:value=>{preferences.lyricsShowTranslation=value;calls.push(["translation",value]);}};
 const module={exports:{}};
 new Function("require","module","exports",compiled)(name=>{
  if(name==="react")return React;
  if(name==="react-native")return {Platform:{OS:os,Version:version},Pressable:"Pressable",Text:"Text",View:"View",StyleSheet:{create:s=>s}};
  if(name==="./navigation-preferences")return {useNavigationPreferences:()=>preferences};
  if(name==="./AndroidSymbol")return {AndroidSymbol:"AndroidSymbol"};
  if(name==="./IOSNativeSettings")return {IOSGlassIconButton:"IOSGlassIconButton",hasIOSGlassIconButton:nativeControls};
  if(name==="./AndroidGlassSettingsButton")return {AndroidGlassSettingsButton:"AndroidGlassSettingsButton",hasAndroidGlassSettingsButton:nativeControls};
  if(name==="./ios-platform-version")return {iosMajorVersion:value=>Number.parseInt(String(value),10)||0};
  return {swiftUI:{Host:"SFHost",Image:"SFImage"}};
 },module,module.exports);
 return {render:()=>module.exports.LyricsDisplayControls().props.children[0],preferences,calls};
}

for(const os of ["ios","android"])test(`${os} lyric icons are independent accessible switches with full touch targets`,()=>{
 const f=fixture(os);let [roman,translation]=f.render();
 assert.equal(roman.props.accessibilityRole,"switch");assert.equal(roman.props.accessibilityLabel,"罗马音");
 assert.equal(translation.props.accessibilityLabel,"翻译");
 assert.deepEqual(roman.props.accessibilityState,{checked:true});assert.deepEqual(translation.props.accessibilityState,{checked:true});
 const style=Object.assign({},...roman.props.style({pressed:false}));assert.equal(style.width,44);assert.equal(style.height,44);
 roman.props.onPress();[roman,translation]=f.render();assert.equal(roman.props.accessibilityState.checked,false);assert.equal(translation.props.accessibilityState.checked,true);
 translation.props.onPress();[roman,translation]=f.render();assert.equal(roman.props.accessibilityState.checked,false);assert.equal(translation.props.accessibilityState.checked,false);
 roman.props.onPress();assert.deepEqual(f.calls,[["romanization",false],["translation",false],["romanization",true]]);
});

test("SF glyphs use the intended icons and keep a supported translation symbol on older iOS",()=>{
 const previous=globalThis.expo;globalThis.expo={getViewConfig:()=>({})};
 try{
  for(const [version,expected]of [["16.4","character.bubble"],["26.2","translate"]]){
   const [roman,translation]=fixture("ios",version).render();
   const glyph=button=>{const node=button.props.children[0],icon=node.type(node.props);return icon.props.children[0].props.children[0].props.systemName;};
   assert.equal(glyph(roman),"text.bubble");assert.equal(glyph(translation),expected);
  }
 }finally{globalThis.expo=previous;}
});

for(const os of ["ios","android"])test(`${os} lyrics reuse the original glass action component without reducing button geometry`,()=>{
 const f=fixture(os,"26.2",true);let [roman,translation]=f.render();
 assert.deepEqual(roman.props.style,{width:44,height:44});
 const control=roman.props.children[0];assert.equal(control.type,os==="ios"?"IOSGlassIconButton":"AndroidGlassSettingsButton");
 assert.equal(control.props.symbol,"text.bubble");assert.equal(control.props.iconSize,16);assert.equal(control.props.selected,true);
 assert.equal(translation.props.children[0].props.symbol,"translate");
 control.props.onPress();[roman,translation]=f.render();
 assert.equal(roman.props.children[0].props.selected,false);assert.equal(translation.props.children[0].props.selected,true);
 if(os==="ios")assert.equal(roman.props.children[0].props.value,"关闭");else assert.equal(roman.props.children[0].props.accessibilityLabel,"罗马音，关闭");
});
