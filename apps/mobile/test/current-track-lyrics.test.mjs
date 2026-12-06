import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['apps/mobile/src/current-track-lyrics.tsx'],bundle:true,platform:'node',format:'cjs',external:['react','react-native','./navigation-preferences','expo-document-picker','./lyric-files','./online-lyrics'],write:false});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
const wordDoc=text=>({format:'lys',timed:true,source:{source:'online',text},lines:[{id:text,text,startMs:1000,endMs:3000,words:[{text,startMs:1000,endMs:3000}]}]});
function fixture(lookup=async track=>wordDoc(track.title)){
 const cells=[],effects=[],requests=[];let cursor=0,reads=0,player={selectedUri:'file:///a.m4a',metadata:{title:'A',artist:'Artist',durationMs:10000},durationMs:10000,playing:false};
 let preferences={onlineLyricsReady:true,onlineLyricsEnabled:true};
 const changed=(a,b)=>!a||a.some((value,i)=>value!==b[i]);
 const contexts=[];
 const listeners=new Set(),appState={currentState:'active',addEventListener(_event,handler){listeners.add(handler);return{remove:()=>listeners.delete(handler)};}};
 const react={createContext(value){const context={value,Provider:Symbol()};contexts.push(context);return context;},useContext:context=>context.value,
  createElement(type,props,...children){const context=contexts.find(context=>context.Provider===type);if(context)context.value=props.value;return{type,props:{...props,children}};},
  useState(value){const i=cursor++;cells[i]??={value};return[cells[i].value,v=>{cells[i].value=typeof v==='function'?v(cells[i].value):v;}];},
  useRef(value){const i=cursor++;return cells[i]??={current:value};},
  useEffect(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps)){const old=cells[i];cells[i]={deps};effects.push(()=>{old?.cleanup?.();cells[i].cleanup=fn();});}},
  useCallback(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps))cells[i]={deps,value:fn};return cells[i].value;}};
 const m={exports:{}};new Function('require','module','exports',compiled.outputFiles[0].text)(name=>name==='react'?react:name==='react-native'?{AppState:appState}:name==='expo-document-picker'?{}:name.endsWith('navigation-preferences')?{useNavigationPreferences:()=>preferences}:name.endsWith('lyric-files')?{readFileLyrics:async()=>{reads++;return[{text:'[0:1]本地逐行',source:'embedded'}];}}:name.endsWith('online-lyrics')?{fetchOnlineWordLyrics:(track,options)=>{requests.push({track,options});return lookup(track,options);}}:(()=>{throw Error(name);})(),m,m.exports);
 const render=(patch={})=>{player={...player,...patch};cursor=0;const result=m.exports.CurrentTrackLyricsProvider({player,children:'player, no lyric panels mounted'});while(effects.length)effects.shift()();return result.props.value.state;};
 return{requests,render,consumer:uri=>m.exports.useCurrentTrackLyrics(uri),get reads(){return reads;},preferences(patch){preferences={...preferences,...patch};return render();},
  appState(value){appState.currentState=value;for(const listener of [...listeners])listener(value);}};
}
test('selection starts lyric lookup before playback or any lyric panel is opened',async()=>{
 const f=fixture();f.render();await tick();const api=f.render();assert.equal(f.requests.length,1);assert.equal(api.document.lines[0].text,'A');assert.equal(f.reads,1);
});
test('returning from network settings retries an unsuccessful current-song lookup',async()=>{
 let attempts=0;
 const f=fixture(async()=>++attempts===1?null:wordDoc('reconnected'));
 f.render();await tick();f.render();assert.equal(f.requests.length,1);
 f.appState('background');f.appState('active');f.render();await tick();
 assert.equal(f.render().document.lines[0].text,'reconnected');
 assert.equal(f.requests.length,2);
 f.appState('inactive');f.appState('active');f.render();await tick();
 assert.equal(f.requests.length,2);
});
test('foreground recovery respects disabled lookup and incomplete track metadata',async()=>{
 for(const patch of [{onlineLyricsEnabled:false},{metadata:{title:'A',artist:'',durationMs:10000}},{metadata:{title:123,artist:'Artist',durationMs:10000}},{metadata:{title:'A',artist:'Artist',durationMs:0},durationMs:0}]){
  const f=fixture(async()=>null);
  if('onlineLyricsEnabled' in patch)f.preferences(patch);
  else f.render(patch);
  await tick();f.render();const reads=f.reads;
  f.appState('background');f.appState('active');f.render();await tick();
  assert.equal(f.requests.length,0);assert.equal(f.reads,reads);
 }
});
test('foreground recovery neither duplicates pending lookup nor refetches freshly published words',async()=>{
 let resolve;const f=fixture(()=>new Promise(r=>{resolve=r;}));
 f.render();await tick();
 f.appState('background');f.appState('active');f.render();await tick();
 assert.equal(f.requests.length,1);
 resolve(wordDoc('ready'));await tick();
 // The native foreground event can precede React's next document render.
 f.appState('background');f.appState('active');f.render();await tick();
 assert.equal(f.requests.length,1);
 assert.equal(f.render().document.lines[0].text,'ready');
});
test('tabs and both orientations share the same pending request and ready current document',async()=>{
 let resolve;const f=fixture(()=>new Promise(r=>{resolve=r;}));f.render();await tick();
 for(const patch of [{page:'lyrics'},{page:'library'},{width:844,height:390},{width:390,height:844},{page:'lyrics'}])f.render(patch);
 assert.equal(f.requests.length,1);assert.equal(f.reads,1);assert.equal(f.requests[0].options.signal.aborted,false);
 resolve(wordDoc('ready'));await tick();f.render();const doc=f.consumer('file:///a.m4a').document;
 f.render({page:'space'});f.render({width:844,height:390});assert.equal(f.consumer('file:///a.m4a').document,doc);assert.equal(f.requests.length,1);
});
test('switching tracks hides the previous document on the first render and aborts stale lookup',async()=>{
 const pending=[],f=fixture((_track,options)=>new Promise(resolve=>pending.push({resolve,options})));
 f.render();await tick();pending[0].options.onWordsReady(wordDoc('A'));f.render();assert.equal(f.consumer('file:///a.m4a').document.lines[0].text,'A');
 const next=f.render({selectedUri:'file:///b.m4a',metadata:{title:'B',artist:'Artist',durationMs:10000}});
 assert.equal(next.document,null);assert.equal(f.consumer('file:///a.m4a'),null);assert.equal(pending[0].options.signal.aborted,true);
 await tick();pending[0].resolve(wordDoc('obsolete A'));await tick();assert.equal(f.render().document.lines[0].text,'本地逐行');
 pending[1].resolve(wordDoc('B'));await tick();assert.equal(f.render().document.lines[0].text,'B');
});
test('only the current song is retained; returning to an older selection starts a fresh lookup',async()=>{
 const f=fixture();f.render();await tick();f.render();
 f.render({selectedUri:'file:///b.m4a',metadata:{title:'B',artist:'Artist',durationMs:10000}});await tick();f.render();
 f.render({selectedUri:'file:///a.m4a',metadata:{title:'A',artist:'Artist',durationMs:10000}});await tick();f.render();
 assert.deepEqual(f.requests.map(request=>request.track.title),['A','B','A']);assert.equal(f.consumer('file:///b.m4a'),null);
});
test('preferences hydrate before prewarming, and preview data never triggers network lookup',async()=>{
 const f=fixture();f.preferences({onlineLyricsReady:false});await tick();assert.equal(f.reads,0);assert.equal(f.requests.length,0);
 f.preferences({onlineLyricsReady:true,onlineLyricsEnabled:false});await tick();assert.equal(f.reads,1);assert.equal(f.requests.length,0);
 const preview=fixture();preview.render({previewMode:true,metadata:{title:'Preview',artist:'Artist',durationMs:10000,lyrics:'[0:1]预览歌词'}});await tick();
 assert.equal(preview.requests.length,0);assert.equal(preview.render().document.lines[0].text,'预览歌词');
});


const importModelBundle=await build({entryPoints:['apps/mobile/src/file-open-lyrics.ts'],bundle:true,platform:'node',format:'cjs',external:['./online-lyrics'],write:false});
const importModel={exports:{}};new Function('require','module','exports',importModelBundle.outputFiles[0].text)(()=>({}),importModel,importModel.exports);
test('foreground recovery retries adopted file-open work without a parallel fallback request',async()=>{
 let attempts=0;
 const store=new importModel.exports.FileOpenLyrics(async()=>++attempts===1?null:wordDoc('import recovered'));
 store.configure({ready:true,onlineEnabled:true});
 store.open('open',{title:'A',artist:'Artist',durationMs:10000},Promise.resolve([{text:'[0:1]local',source:'embedded'}]));
 store.bind('open','hash-a');await tick();
 const f=fixture();f.render({fileOpenLyrics:store,queue:[{contentHash:'hash-a'}],queueIndex:0});await tick();f.render();
 f.appState('background');f.appState('active');await tick();
 assert.equal(f.render().document.lines[0].text,'import recovered');
 assert.equal(attempts,2);assert.equal(f.requests.length,0);assert.equal(f.reads,0);
 store.dispose();
});
test('file-open work is adopted across retained URI changes without another read or request',async()=>{
 let resolve;const started=[];const store=new importModel.exports.FileOpenLyrics((track,options)=>{started.push({track,options});return new Promise(r=>{resolve=r;});});
 store.configure({ready:true,onlineEnabled:true});store.open('open',{title:'A',artist:'Artist',durationMs:10000},Promise.resolve([{text:'[0:1]local',source:'embedded'}]));store.bind('open','hash-a');await tick();
 const f=fixture();f.render({fileOpenLyrics:store,selectedUri:'file:///retained.mhas',queue:[{contentHash:'hash-a'}],queueIndex:0});await tick();f.render();
 assert.equal(f.requests.length,0);assert.equal(f.reads,0);assert.equal(started.length,1);
 f.render({selectedUri:'file:///relocated.mhas'});await tick();assert.equal(started[0].options.signal.aborted,false);assert.equal(f.requests.length,0);assert.equal(f.reads,0);
 resolve(wordDoc('import ready'));await tick();assert.equal(f.render().document.lines[0].text,'import ready');store.dispose();
});
test('late preference hydration cannot race a second fallback lookup against the import job',async()=>{
 const started=[];const store=new importModel.exports.FileOpenLyrics(async(track,options)=>{started.push({track,options});return wordDoc('early');});
 store.open('open',{title:'A',artist:'Artist',durationMs:10000},Promise.resolve([{text:'[0:1]local',source:'embedded'}]));store.bind('open','hash-a');
 const f=fixture();f.preferences({onlineLyricsReady:false});f.render({fileOpenLyrics:store,queue:[{contentHash:'hash-a'}],queueIndex:0});await tick();
 f.preferences({onlineLyricsReady:true});await tick();f.render();await tick();assert.equal(f.render().document.lines[0].text,'early');
 assert.equal(started.length,1);assert.equal(f.requests.length,0);assert.equal(f.reads,0);store.dispose();
});
