import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['apps/mobile/src/navigation-preferences.tsx'],bundle:true,platform:'node',format:'cjs',external:['react','expo-file-system/legacy'],write:false});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
function fixture(read){
 const cells=[],effects=[],writes=[];let cursor=0;
 const react={createContext:v=>({value:v,Provider:'Provider'}),useContext:c=>c.value,createElement:(type,props,...children)=>({type,props:{...props,children}}),
  useState(v){const i=cursor++;if(!(i in cells))cells[i]=v;return[cells[i],n=>{cells[i]=typeof n==='function'?n(cells[i]):n;}];},
  useRef(v){const i=cursor++;return cells[i]??={current:v};},useEffect(fn){const i=cursor++;if(!(i in cells)){cells[i]=true;effects.push(fn);}}};
 const fs={documentDirectory:'file:///preferences/',readAsStringAsync:()=>read,writeAsStringAsync:async(_file,text)=>writes.push(JSON.parse(text))};
 const m={exports:{}};new Function('require','module','exports',compiled.outputFiles[0].text)(name=>name==='react'?react:fs,m,m.exports);
 return {writes,render(){cursor=0;const tree=m.exports.NavigationPreferencesProvider({children:null});while(effects.length)effects.shift()();return tree.props.value;}};
}
test('saved disable is restored before online lookup is permitted',async()=>{
 let resolve;const f=fixture(new Promise(r=>{resolve=r;}));const initial=f.render();assert.equal(initial.onlineLyricsReady,false);
 resolve(JSON.stringify({onlineLyricsEnabled:false}));await tick();const restored=f.render();assert.equal(restored.onlineLyricsReady,true);assert.equal(restored.onlineLyricsEnabled,false);
});
test('new installs enable optional lookup after loading preferences and the disable persists',async()=>{
 const f=fixture(Promise.resolve('{}'));f.render();await tick();let api=f.render();assert.equal(api.onlineLyricsReady,true);assert.equal(api.onlineLyricsEnabled,true);
 api.setOnlineLyricsEnabled(false);await tick();api=f.render();assert.equal(api.onlineLyricsEnabled,false);assert.equal(f.writes.at(-1).onlineLyricsEnabled,false);
 assert(!Object.hasOwn(f.writes.at(-1),'onlineLyricsReady'),'hydration state is not saved as a preference');
});
test('an early user choice is not undone by a late preferences read',async()=>{
 let resolve;const f=fixture(new Promise(r=>{resolve=r;}));f.render().setOnlineLyricsEnabled(false);
 resolve(JSON.stringify({onlineLyricsEnabled:true,sideTabPosition:'left'}));await tick();const api=f.render();assert.equal(api.onlineLyricsEnabled,false);assert.equal(api.sideTabPosition,'left');
 assert.equal(f.writes.at(-1).onlineLyricsEnabled,false);assert.equal(f.writes.at(-1).sideTabPosition,'left');
});
