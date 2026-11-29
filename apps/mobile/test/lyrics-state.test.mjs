import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['apps/mobile/src/use-track-lyrics.ts'],bundle:true,platform:'node',format:'cjs',external:['react','expo-document-picker','./lyric-files','./online-lyrics'],write:false});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
function fixture(readFile,lookup=async()=>null){
 const cells=[],effects=[],requests=[];let cursor=0,options={uri:'file:///song-a.m4a',metadataLyrics:undefined,active:true},reads=0;
 const changed=(a,b)=>!a||a.some((v,i)=>v!==b[i]);
 const React={
  useState(value){const i=cursor++;cells[i]??={value};return[cells[i].value,v=>{cells[i].value=typeof v==='function'?v(cells[i].value):v;}];},
  useRef(value){const i=cursor++;return cells[i]??={current:value};},
  useEffect(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps)){const old=cells[i];cells[i]={deps};effects.push(()=>{old?.cleanup?.();cells[i].cleanup=fn();});}},
  useCallback(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps))cells[i]={value:fn,deps};return cells[i].value;},
 };
 const mod={exports:{}};new Function('require','module','exports',compiled.outputFiles[0].text)(name=>name==='react'?React:name==='expo-document-picker'?{}:name.endsWith('online-lyrics')?{fetchOnlineWordLyrics:(track,opts)=>{requests.push({track,signal:opts.signal});return lookup(track,opts);}}:name.endsWith('lyric-files')?{readFileLyrics:async uri=>{reads++;return readFile(uri);}}:(()=>{throw Error(name);})(),mod,mod.exports);
 return{requests,render(update={}){options={...options,...update};cursor=0;const api=mod.exports.useTrackLyrics(options);while(effects.length)effects.shift()();return api;},get reads(){return reads;}};
}
test('tab switches retain the current lyric document and do not re-read or reset its rows',async()=>{
 const f=fixture(async uri=>[{text:'[0:0]'+uri+'\n[0:5]second',source:'embedded'}]);f.render();await tick();let api=f.render();const original=api.document;assert.equal(original.lines.length,2);
 for(let i=0;i<3;i++){api=f.render({active:false});assert.equal(api.document,original);api=f.render({active:true});await tick();assert.equal(f.render().document,original);}
 assert.equal(f.reads,1);
 f.render({uri:'file:///song-b.m4a'});await tick();api=f.render();assert.notEqual(api.document,original);assert.equal(f.reads,2);assert(api.document.lines[0].text.includes('song-b'));
});
test('an unfinished lyric read cannot publish after leaving its page; returning resumes a valid load',async()=>{
 const pending=[],f=fixture(()=>new Promise(resolve=>pending.push(resolve)));f.render();assert.equal(pending.length,1);
 f.render({active:false});pending[0]([{text:'[0:0]obsolete',source:'embedded'}]);await tick();assert.equal(f.render().document,null);
 f.render({active:true});assert.equal(pending.length,2);pending[1]([{text:'[0:0]current',source:'embedded'}]);await tick();const api=f.render();assert.equal(api.document.lines[0].text,'current');assert.equal(api.loading,false);
});

test('word-timed supplied lyrics outrank an earlier line-only tag without reading audio',async()=>{
 const f=fixture(async()=>{throw Error('no file read needed');});
 f.render({metadataLyrics:[{text:'[0:1]逐行\n[0:4]下一句',source:'embedded'},{text:'[0:1]<0:1>逐<0:2>词<0:4>',source:'embedded'}]});
 await tick();const doc=f.render().document;
 assert.equal(doc.lines[0].text,'逐词');assert.equal(doc.lines[0].words.length,2);assert.equal(f.reads,0);
});

test('a line-only metadata tag cannot prevent discovery of embedded word timings',async()=>{
 const f=fixture(async()=>[{text:'[0:1]只有逐行\n[0:4]下一句',source:'embedded'},{text:'[1000,3000](1000,1000,0)逐(2000,2000,0)词',source:'embedded'}]);
 f.render({metadataLyrics:'[0:1]只有逐行\n[0:4]下一句'});await tick();const doc=f.render().document;
 assert.equal(doc.format,'yrc');assert.equal(doc.lines[0].text,'逐词');assert.equal(doc.lines[0].words.length,2);
 assert.equal(f.reads,1);
 f.render({active:false});f.render({active:true});await tick();assert.equal(f.reads,1);
});

test('an explicitly imported external lyric remains the user-selected source',async()=>{
 const f=fixture(async()=>{throw Error('external selection needs no file read');});
 f.render({metadataLyrics:[{text:'[0:1]<0:1>内<0:2>嵌<0:4>',source:'embedded'},{text:'[0:1]用户导入',source:'external'}]});
 await tick();assert.equal(f.render().document.lines[0].text,'用户导入');assert.equal(f.reads,0);
});

test('a lower-quality embedded fallback cannot replace supplied timed lyrics',async()=>{
 const f=fixture(async()=>[{text:'untimed fallback',source:'embedded'}]);
 f.render({metadataLyrics:'[0:1]原有逐行\n[0:4]下一句'});await tick();assert.equal(f.render().document.lines[0].text,'原有逐行');
});

const onlineTrack={title:'Test',artist:'Artist',durationMs:10000};
const onlineDoc={format:'lys',timed:true,source:{text:'',source:'online'},lines:[{id:'word',text:'逐词',startMs:1000,endMs:3000,words:[{text:'逐',startMs:1000,endMs:2000},{text:'词',startMs:2000,endMs:3000}]}]};
test('local line lyrics remain visible while word lookup is pending, then upgrade without another file read',async()=>{
 let resolve;const f=fixture(async()=>[{text:'[0:1]本地逐行',source:'embedded'}],()=>new Promise(r=>{resolve=r;}));
 f.render({onlineEnabled:true,track:onlineTrack});await tick();let api=f.render();assert.equal(api.loading,false);assert.equal(api.document.lines[0].text,'本地逐行');assert.equal(f.requests.length,1);
 resolve(onlineDoc);await tick();assert.equal(f.render().document,onlineDoc);
 f.render({active:false});f.render({active:true});await tick();assert.equal(f.requests.length,1);assert.equal(f.reads,1);
});
test('disabling online lyrics and existing explicit/word-timed sources issue no lookup',async()=>{
 for(const patch of [{onlineEnabled:false},{metadataLyrics:[{text:'[0:1]外部',source:'external'}]},{metadataLyrics:'[0:1]<0:1>逐<0:2>词<0:3>'}]){
  const f=fixture(async()=>[]);f.render({onlineEnabled:true,track:onlineTrack,...patch});await tick();assert.equal(f.requests.length,0);
 }
});
test('a late online answer cannot replace a new song, and leaving aborts the old request',async()=>{
 const pending=[],f=fixture(async()=>[{text:'[0:1]本地',source:'embedded'}],(_track,opts)=>new Promise(resolve=>pending.push({resolve,signal:opts.signal})));
 f.render({onlineEnabled:true,track:onlineTrack});await tick();f.render({uri:'file:///song-b.m4a',track:{...onlineTrack,title:'Song B'}});await tick();
 assert.equal(pending[0].signal.aborted,true);pending[0].resolve(onlineDoc);await tick();assert.equal(f.render().document.lines[0].text,'本地');
 pending[1].resolve(null);await tick();assert.equal(f.render().document.lines[0].text,'本地');
});
test('leaving an unfinished word lookup permits a fresh lookup when returning',async()=>{
 const pending=[],f=fixture(async()=>[{text:'[0:1]本地',source:'embedded'}],()=>new Promise(resolve=>pending.push(resolve)));
 f.render({onlineEnabled:true,track:onlineTrack});await tick();f.render({active:false});pending[0](onlineDoc);await tick();
 f.render({active:true});await tick();assert.equal(f.requests.length,2);pending[1](onlineDoc);await tick();assert.equal(f.render().document,onlineDoc);
});

test('usable words show immediately and survive a later annotation failure',async()=>{
 let fail;const f=fixture(async()=>[{text:'[0:1]本地逐行',source:'embedded'}],(_track,options)=>{options.onWordsReady(onlineDoc);return new Promise((_resolve,reject)=>{fail=reject;});});
 f.render({onlineEnabled:true,track:onlineTrack});await tick();assert.equal(f.render().document,onlineDoc);
 fail(Error('optional annotation timeout'));await tick();assert.equal(f.render().document,onlineDoc);
});
