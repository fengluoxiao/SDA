import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['apps/mobile/src/file-open-lyrics.ts'],bundle:true,platform:'node',format:'cjs',external:['./online-lyrics'],write:false});
const mod={exports:{}};new Function('require','module','exports',compiled.outputFiles[0].text)(()=>({}),mod,mod.exports);
const {FileOpenLyrics}=mod.exports;
const tick=()=>new Promise(resolve=>setImmediate(resolve));
const track={title:'A',artist:'Artist',durationMs:10000};
const local=()=>Promise.resolve([{text:'[0:1]本地逐行',source:'embedded'}]);
const words=text=>({format:'lys',timed:true,source:{source:'online',text},lines:[{id:text,text,startMs:1000,endMs:3000,words:[{text,startMs:1000,endMs:3000}]}]});
function fixture(){
 const requests=[];const store=new FileOpenLyrics((track,options)=>new Promise(resolve=>requests.push({track,options,resolve})));
 store.configure({ready:true,onlineEnabled:true});return{store,requests};
}
test('file-open starts before a hash exists, and binding/selection transfers the same work',async()=>{
 const {store,requests}=fixture();store.select('old');store.open('opening',track,local());await tick();assert.equal(requests.length,1);
 store.bind('opening','hash-a');const job=store.peek('hash-a');store.select('hash-a');assert.equal(store.peek('hash-a'),job);assert.equal(requests[0].options.signal.aborted,false);
 requests[0].resolve(words('ready'));await tick();assert.equal(job.getSnapshot().document.lines[0].text,'ready');assert.equal(job.getSnapshot().complete,true);
 store.dispose();
});
test('only one unselected import is retained while a current song stays available',async()=>{
 const {store,requests}=fixture();store.open('a',track,local());store.bind('a','hash-a');store.select('hash-a');await tick();
 requests[0].resolve(words('A'));await tick();const current=store.peek('hash-a');
 store.open('b',{...track,title:'B'},local());store.bind('b','hash-b');await tick();
 store.open('c',{...track,title:'C'},local());store.bind('c','hash-c');await tick();
 assert.equal(store.peek('hash-b'),undefined);assert.equal(requests[1].options.signal.aborted,true);assert.equal(store.peek('hash-a'),current);
 store.select('hash-c');assert.equal(store.peek('hash-a'),undefined);assert.equal(current.cancelled,true);store.dispose();
});
test('a failed prepared lookup can retry once at a time and keeps usable local lyrics visible',async()=>{
 const {store,requests}=fixture();store.open('a',track,local());store.bind('a','hash-a');await tick();
 requests[0].resolve(null);await tick();const job=store.peek('hash-a');
 assert.equal(job.retry(),true);assert.equal(job.getSnapshot().document.lines[0].text,'本地逐行');
 assert.equal(job.retry(),false);await tick();assert.equal(requests.length,2);
 requests[1].resolve(words('recovered'));await tick();
 assert.equal(job.getSnapshot().document.lines[0].text,'recovered');
 assert.equal(job.retry(),false);store.dispose();assert.equal(job.retry(),false);
});
test('saved disable and incomplete preference hydration issue no online request',async()=>{
 const requests=[],store=new FileOpenLyrics(async(...args)=>{requests.push(args);return null;});
 store.open('a',track,local());store.bind('a','a');await tick();assert.equal(store.peek('a'),undefined);assert.equal(requests.length,0);
 store.configure({ready:true,onlineEnabled:false});await tick();assert.equal(store.peek('a').getSnapshot().document.lines[0].text,'本地逐行');assert.equal(requests.length,0);
 store.configure({ready:true,onlineEnabled:true});await tick();assert.equal(requests.length,1);store.dispose();
});
test('native next-track updates cannot discard an unfinished file-open target',async()=>{
 const {store,requests}=fixture();store.select('playing');store.open('opening',track,local());store.bind('opening','imported');await tick();
 const job=store.peek('imported');store.select('next-playing');assert.equal(store.peek('imported'),job);assert.equal(requests[0].options.signal.aborted,false);
 store.select('imported');assert.equal(store.peek('imported'),job);assert.equal(requests.length,1);store.dispose();
});
test('external lyrics and authored word timings never cause an unnecessary online lookup',async()=>{
 for(const source of [{text:'[0:1]用户文件',source:'external'},{text:'[0:1]<0:1>逐<0:2>词<0:3>',source:'embedded'}]){
  const {store,requests}=fixture();store.open('a',track,Promise.resolve([source]));store.bind('a','a');await tick();assert.equal(requests.length,0);assert.equal(store.peek('a').getSnapshot().complete,true);store.dispose();
 }
});
test('an unavailable duration starts lookup only when import later supplies it',async()=>{
 const {store,requests}=fixture();store.open('a',{...track,durationMs:0},local());store.bind('a','hash-a');await tick();assert.equal(requests.length,0);
 const old=store.peek('hash-a');store.bind('a','hash-a',track);await tick();assert.equal(old.cancelled,true);assert.equal(requests.length,1);store.dispose();
});
test('duplicate/failed imports and disposal cannot publish late data or start more work',async()=>{
 const {store,requests}=fixture();store.open('a',track,local());store.bind('a','hash-a');await tick();const job=store.peek('hash-a');store.discard('a');
 requests[0].options.onWordsReady(words('obsolete'));requests[0].resolve(words('obsolete'));await tick();assert.equal(job.cancelled,true);assert.equal(store.peek('hash-a'),undefined);
 store.dispose();store.open('b',track,local());await tick();assert.equal(requests.length,1);
});
