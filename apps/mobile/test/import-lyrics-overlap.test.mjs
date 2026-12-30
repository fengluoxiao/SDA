import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compile=async(file,external)=> (await build({entryPoints:[file],bundle:true,platform:'node',format:'cjs',external,define:{__DEV__:'false'},write:false})).outputFiles[0].text;
const load=(code,require)=>{const m={exports:{}};new Function('require','module','exports',code)(require,m,m.exports);return m.exports;};
const model=load(await compile('apps/mobile/src/file-open-lyrics.ts',['./online-lyrics']),()=>({}));
const lyrics=load(await compile('apps/mobile/src/mobile-lyrics.ts',[]),()=>({}));
const appCode=await compile('apps/mobile/App.tsx',['*']);
const tick=()=>new Promise(resolve=>setImmediate(resolve));
const deferred=()=>{let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return{promise,resolve,reject};};
class Component { setState(update,callback){const next=typeof update==='function'?update(this.state):update;if(next)this.state={...this.state,...next};callback?.();} }
function fixture({blocked=true,metadataError=false,os='ios',assets=[{uri:'file:///picked.m4a',name:'picked.m4a'}]}={}){
 const hash=deferred(),audio=deferred(),online=deferred(),requests=[],queues=[];let reads=0,prepares=0;
 const Module=load(appCode,name=>name==='react'?{Component}:name==='react-native'?{Platform:{OS:os},AppState:{currentState:'active'}}:name==='expo-document-picker'?{getDocumentAsync:async()=>({canceled:false,assets})}:name.endsWith('/headphone-profiles')?{isHeadphoneFile:name=>/\.sdaheadphone(?:[?#].*)?$/i.test(name),importHeadphoneAsset:async()=>({name:'test'}),openHeadphoneLink:async()=>false}:name.endsWith('/file-open-lyrics')?{...model,FileOpenLyrics:class extends model.FileOpenLyrics{constructor(){super((track,options)=>{requests.push({track,options});return online.promise;});}}}:name.endsWith('/mobile-lyrics')?lyrics:name.endsWith('/lyric-files')?{readFileLyrics:async()=>{reads++;return[{text:'[0:1]本地逐行',source:'embedded'}];}}:name.endsWith('/artwork-color')?{primeArtworkColor:async()=>{}}:name.endsWith('.json')?[]:{});
 const app=new Module.default({});
 const engine={metadata:async()=>{if(metadataError)throw Error('bad header');return JSON.stringify({title:'Song',artist:'Artist',durationMs:10000});},contentHash:async()=>blocked?hash.promise:'hash-a',
  retainQueueTrack:async()=> 'file:///retained.mhas',prepareStereoTrack:async()=>true,discardPickerCopy:async()=>true,configurePlaybackQueue:json=>queues.push(JSON.parse(json))};
 app.engine=engine;app.getEngine=()=>engine;app.onLyricPreparationPreferences({ready:true,onlineEnabled:true});
 app.prepareTrack=async track=>{prepares++;if(blocked)await audio.promise;const prepared={uri:'file:///demux.mhas',name:'demux.mhas',durationMs:10000,release:async()=>{}};app.preparedTracks.set(track.contentHash,prepared);return prepared;};
 return{app,hash,audio,online,requests,queues,get reads(){return reads;},get prepares(){return prepares;}};
}
for(const os of ['ios','android'])test(os+' import starts lyric work before hashing finishes and while audio preparation is blocked',async()=>{
 const f=fixture({os});const importing=f.app.chooseFile();await tick();assert.equal(f.requests.length,1);assert.equal(f.app.state.selectedUri,'');assert.equal(f.prepares,0);
 f.hash.resolve('hash-a');await tick();assert.equal(f.prepares,1);assert.equal(f.app.state.selectedUri,'');
 const doc={format:'lys',timed:true,source:{source:'online',text:'online-only'},lines:[{id:'ready',text:'online-only',startMs:1000,endMs:3000,words:[{text:'online-only',startMs:1000,endMs:3000}]}]};
 f.requests[0].options.onWordsReady(doc);f.online.resolve(doc);await tick();assert.equal(f.app.fileOpenLyrics.peek('hash-a').getSnapshot().document,doc);
 f.audio.resolve();await importing;assert.equal(f.app.state.selectedUri,'file:///retained.mhas');assert.equal(f.app.state.queue[0].contentHash,'hash-a');assert.equal(f.requests.length,1);assert.equal(f.reads,1);
 f.app.fileOpenLyrics.select('hash-a');assert.equal(f.app.fileOpenLyrics.peek('hash-a').getSnapshot().document,doc);
 assert(!JSON.stringify(f.queues).includes('online-only'),'downloaded lyrics never enter persisted native queue metadata');f.app.fileOpenLyrics.dispose();
});
test('metadata failure plus a rejected hash is handled without an orphan lookup',async()=>{
 const f=fixture({metadataError:true});const importing=f.app.chooseFile();f.hash.reject(Error('bad hash'));await importing;
 assert.equal(f.requests.length,0);assert.equal(f.app.state.queue[0].preparation.state,'failed');assert.equal(f.app.state.busy,false);f.app.fileOpenLyrics.dispose();
});
test('a batch warms only its first import target instead of retaining a lyric history for every file',async()=>{
 const f=fixture({blocked:false,assets:[{uri:'file:///a.m4a',name:'a.m4a'},{uri:'file:///b.m4a',name:'b.m4a'}]});
 let i=0;f.app.getEngine().contentHash=async()=>`hash-${++i}`;
 await f.app.chooseFile();await tick();assert.equal(f.requests.length,1);assert(f.app.fileOpenLyrics.peek('hash-1'));assert.equal(f.app.fileOpenLyrics.peek('hash-2'),undefined);f.app.fileOpenLyrics.dispose();
});
