import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['apps/mobile/src/use-track-lyrics.ts'],bundle:true,platform:'node',format:'cjs',external:['react','expo-document-picker','./lyric-files'],write:false});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
function fixture(readFile){
 const cells=[],effects=[];let cursor=0,options={uri:'file:///song-a.m4a',metadataLyrics:undefined,active:true},reads=0;
 const changed=(a,b)=>!a||a.some((v,i)=>v!==b[i]);
 const React={
  useState(value){const i=cursor++;cells[i]??={value};return[cells[i].value,v=>{cells[i].value=typeof v==='function'?v(cells[i].value):v;}];},
  useRef(value){const i=cursor++;return cells[i]??={current:value};},
  useEffect(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps)){const old=cells[i];cells[i]={deps};effects.push(()=>{old?.cleanup?.();cells[i].cleanup=fn();});}},
  useCallback(fn,deps){const i=cursor++;if(!cells[i]||changed(cells[i].deps,deps))cells[i]={value:fn,deps};return cells[i].value;},
 };
 const mod={exports:{}};new Function('require','module','exports',compiled.outputFiles[0].text)(name=>name==='react'?React:name==='expo-document-picker'?{}:name.endsWith('lyric-files')?{readFileLyrics:async uri=>{reads++;return readFile(uri);}}:(()=>{throw Error(name);})(),mod,mod.exports);
 return{render(update={}){options={...options,...update};cursor=0;const api=mod.exports.useTrackLyrics(options);while(effects.length)effects.shift()();return api;},get reads(){return reads;}};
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
