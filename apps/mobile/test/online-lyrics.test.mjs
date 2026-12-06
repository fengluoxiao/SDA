import assert from 'node:assert/strict';
import {test} from 'node:test';
import {build} from 'esbuild';
const result=await build({stdin:{contents:'export * from "./apps/mobile/src/online-lyrics";export * from "./apps/mobile/src/qrc-lyrics";export * from "./apps/mobile/src/lyric-karaoke";',resolveDir:process.cwd()},bundle:true,platform:'neutral',format:'cjs',write:false});
const module={exports:{}};new Function('module','exports',result.outputFiles[0].text)(module,module.exports);
const {fetchOnlineWordLyrics,matchingLyricTrack,qrcRows,qrcToLys,unpackQrc,karaokeWordRanges}=module.exports;
const track={title:'A Test Pt.2',artist:'Test Artist',album:'Album - EP',durationMs:10000};
const candidate={id:'123',mid:'abc123',title:track.title,artists:[track.artist],album:'Album',durationMs:10000};
const xml='<QrcInfos><LyricInfo><Lyric_1 LyricContent="[1000,1000]甲(1000,500)乙(1500,500)"/></LyricInfo></QrcInfos>';
const response=data=>({ok:true,headers:{get(){return null;}},text:async()=>JSON.stringify(data)});
function fixture(options={}){
 const calls=[];
 const fetcher=async(url,init={})=>{
  calls.push({url,init});
  if((url.includes('client_search_cp')||url.includes('search_for_qq_cp')))return response({code:0,data:{song:{list:options.mismatch?[]:[{songid:123,songmid:'abc123',songname:track.title,singer:[{name:track.artist}],albumname:'Album',interval:10}]}}});
  if(url.includes('musicu.fcg'))return response({code:0,request:{code:0,data:{lyric:options.lyric??xml,trans:'[00:01.000]Translation',roma:'[00:01.000]ka na'}}});
  if(url.includes('/api/search/'))return response({code:200,result:{songs:[{id:456,name:track.title,artists:[{name:track.artist}],album:{name:'Album'},duration:10000}]}});
  return response({code:200,yrc:{lyric:options.yrc??''}});
 };
 return {calls,fetcher};
}
test('matching requires exact title/artist and close duration, including part/live/cover differences',()=>{
 assert.equal(matchingLyricTrack(track,[{...candidate,title:'A Test Pt.1'},candidate]),candidate);
 for(const patch of [{title:'A Test Pt.2 (Live)'},{artists:['Cover Artist']},{durationMs:12000}])assert.equal(matchingLyricTrack(track,[{...candidate,...patch}]),null);
 for(const patch of [{title:''},{artist:''},{durationMs:0},{durationMs:NaN}])assert.equal(matchingLyricTrack({...track,...patch},[candidate]),null);
});
test('QQ word data reaches the existing karaoke ranges and keeps separate annotations',async()=>{
 const f=fixture(),doc=await fetchOnlineWordLyrics(track,{fetcher:f.fetcher});
 assert.equal(doc.source.source,'online');assert.equal(doc.source.provider,'qq');assert.equal(doc.lines[0].text,'甲乙');
 assert.deepEqual(karaokeWordRanges(doc.lines[0]).map(word=>[word.startMs,word.endMs]),[[1000,1500],[1500,2000]]);
 assert.equal(doc.lines[0].translation,'Translation');assert.equal(doc.lines[0].romanization,'ka na');
 assert.equal(f.calls.filter(call=>call.url.includes('musicu.fcg')).length,1);
 assert.equal(f.calls.filter(call=>call.url.includes('/api/search/')).length,1);
 const body=JSON.parse(f.calls.find(call=>call.url.includes('musicu.fcg')).init.body);assert.equal(body.request.param.songID,123);assert.equal(body.request.param.qrc,1);
 assert(!JSON.stringify(f.calls).includes('file:///'),'audio/file paths are never sent');
});

test('word timing is published before optional annotations, and that published snapshot is immutable',async()=>{
 const f=fixture();let snapshot;
 const doc=await fetchOnlineWordLyrics(track,{fetcher:f.fetcher,onWordsReady:ready=>{snapshot=ready;assert.equal(ready.lines[0].translation,undefined);assert.equal(ready.lines[0].words.length,2);}});
 assert(snapshot);assert.notEqual(snapshot,doc);assert.notEqual(snapshot.lines[0],doc.lines[0]);
 assert.equal(snapshot.lines[0].translation,undefined);assert.equal(doc.lines[0].translation,'Translation');
});
test('NetEase YRC is used if QQ has no matching word-timed source',async()=>{
 const f=fixture({mismatch:true,yrc:'[1000,1000](1000,500,0)甲(1500,500,0)乙'});
 const doc=await fetchOnlineWordLyrics(track,{fetcher:f.fetcher});assert.equal(doc.source.provider,'netease');assert.equal(doc.lines[0].words.length,2);
 assert(!f.calls.some(call=>call.url.includes('musicu.fcg')),'do not fetch a mismatched song');
});
test('a broken primary QQ search falls back to its alternate endpoint',async()=>{
 const f=fixture(),paths=[];
 const doc=await fetchOnlineWordLyrics(track,{fetcher:async(url,init)=>{paths.push(url);if(url.includes('search_for_qq_cp'))return{ok:false,status:500};return f.fetcher(url,init);}});
 assert.equal(doc.source.provider,'qq');assert(paths.some(url=>url.includes('client_search_cp')));
});
test('a matched QQ release with only line lyrics cannot hide another matched word-timed release',async()=>{
 const f=fixture(),ids=[];
 const doc=await fetchOnlineWordLyrics(track,{fetcher:async(url,init)=>{
  if(url.includes('search_for_qq_cp'))return response({data:{song:{list:[123,124].map(id=>({songid:id,songmid:'mid'+id,songname:track.title,singer:[{name:track.artist}],albumname:'Album',interval:10}))}}});
  if(url.includes('musicu.fcg')){const id=JSON.parse(init.body).request.param.songID;ids.push(id);return response({code:0,request:{code:0,data:{lyric:id===123?'[00:01]逐行':xml}}});}
  return f.fetcher(url,init);
 }});
 assert.deepEqual(ids,[123,124]);assert.equal(doc.lines[0].words.length,2);
});
test('NetEase tries up to four verified releases instead of stopping at the first line-only version',async()=>{
 const f=fixture({mismatch:true}),ids=[];
 const doc=await fetchOnlineWordLyrics(track,{fetcher:async(url,init)=>{
  if(url.includes('/api/search/'))return response({result:{songs:[1,2,3,4,5].map(id=>({id,name:track.title,artists:[{name:track.artist}],album:{name:'Album'},duration:10000}))}});
  if(url.includes('/lyric/')){const id=new URL(url).searchParams.get('id');ids.push(id);return response({code:200,lrc:{lyric:'[00:01]逐行'},yrc:{lyric:id==='4'?'[1000,1000](1000,500,0)甲(1500,500,0)乙':''}});}
  return f.fetcher(url,init);
 }});
 assert.deepEqual(ids,['1','2','3','4']);assert.equal(doc.source.provider,'netease');assert.equal(doc.lines[0].words.length,2);
});
test('ordinary line-only replies never get promoted to word timing',async()=>{
 const f=fixture({lyric:'[00:01]只有逐行',yrc:''});assert.equal(await fetchOnlineWordLyrics(track,{fetcher:f.fetcher}),null);
});
test('offline and failed providers return no replacement instead of interrupting local playback',async()=>{
 const calls=[];const doc=await fetchOnlineWordLyrics(track,{fetcher:async url=>{calls.push(url);throw Error('offline');}});
 assert.equal(doc,null);assert.equal(calls.length,3);
});
test('cancellation and the total deadline stop pending requests',async()=>{
 const controller=new AbortController();controller.abort();let calls=0;
 assert.equal(await fetchOnlineWordLyrics(track,{signal:controller.signal,fetcher:async()=>{calls++;throw Error('unexpected');}}),null);assert.equal(calls,0);
 const fetcher=async(_url,init)=>new Promise((_resolve,reject)=>init.signal.addEventListener('abort',()=>reject(Error('cancelled'))));
 assert.equal(await fetchOnlineWordLyrics(track,{fetcher,timeoutMs:5}),null);
});

const deferred=()=>{let resolve;const promise=new Promise(r=>resolve=r);return{promise,resolve};};
const turn=()=>new Promise(resolve=>setImmediate(resolve));
const netWords={code:200,yrc:{lyric:'[1000,1000](1000,500,0)甲(1500,500,0)乙'},romalrc:{lyric:'[00:01]ka na'}};

test('a cellular connection taking three seconds can still return verified lyrics', async t => {
 t.mock.timers.enable({apis:['setTimeout']});
 const f=fixture({mismatch:true}),requests=[];
 const pending=fetchOnlineWordLyrics(track,{fetcher:(url,init)=>new Promise((resolve,reject)=>{
  requests.push({url,signal:init.signal});
  const timer=setTimeout(()=>resolve(url.includes('/lyric/')?response(netWords):f.fetcher(url,init)),3000);
  init.signal.addEventListener('abort',()=>{clearTimeout(timer);reject(new DOMException('Aborted','AbortError'));},{once:true});
 })});
 t.mock.timers.tick(3000);await turn();
 t.mock.timers.tick(3000);await turn();
 const doc=await pending;
 assert.equal(doc?.source.provider,'netease');
 assert.equal(doc.lines[0].words.length,2);
 assert(requests.length>0);
});

test('a transient mobile network failure retries without changing the song match', async t => {
 t.mock.timers.enable({apis:['setTimeout']});
 const f=fixture({mismatch:true}),calls=[];
 const pending=fetchOnlineWordLyrics(track,{fetcher:async(url,init)=>{
  calls.push(url);
  if(url.includes('qq.com'))return response({code:0,data:{song:{list:[]}}});
  if(url.includes('/api/search/')&&calls.filter(value=>value===url).length===1)throw new TypeError('Network request failed');
  if(url.includes('/lyric/'))return response(netWords);
  return f.fetcher(url,init);
 }});
 await turn();t.mock.timers.tick(1000);await turn();
 const doc=await pending;
 assert.equal(doc?.source.provider,'netease');
 assert.equal(calls.filter(url=>url.includes('/api/search/')).length,2);
});

test('a network retry is bounded and leaving the song cancels the retry delay', async t => {
 t.mock.timers.enable({apis:['setTimeout']});
 for(const cancel of [false,true]){
  const controller=new AbortController(),calls=[];
  const pending=fetchOnlineWordLyrics(track,{signal:controller.signal,fetcher:async url=>{
   calls.push(url);
   if(url.includes('qq.com'))return response({code:0,data:{song:{list:[]}}});
   throw new TypeError('Network request failed');
  }});
  await turn();
  if(cancel)controller.abort();
  else t.mock.timers.tick(500);
  await turn();
  assert.equal(await pending,null);
  const count=calls.filter(url=>url.includes('/api/search/')).length;
  assert.equal(count,cancel?1:2);
  t.mock.timers.tick(60000);await turn();
  assert.equal(calls.filter(url=>url.includes('/api/search/')).length,count);
 }
});

test('both catalog searches start immediately and a slow QQ search cannot delay verified NetEase words',async()=>{
 const slow=deferred(),f=fixture(),calls=[],published=[];
 const pending=fetchOnlineWordLyrics(track,{onWordsReady:d=>published.push(d),fetcher:async(url,init)=>{
  calls.push({url,signal:init.signal});
  if(url.includes('search_for_qq_cp'))return slow.promise;
  if(url.includes('/lyric/'))return response(netWords);
  return f.fetcher(url,init);
 }});
 assert(calls.some(c=>c.url.includes('search_for_qq_cp')));assert(calls.some(c=>c.url.includes('/api/search/')));
 const result=await pending;assert.equal(result.source.provider,'netease');assert.equal(result.lines[0].romanization,'ka na');
 assert(calls.find(c=>c.url.includes('search_for_qq_cp')).signal.aborted);
 slow.resolve(response({data:{song:{list:[{songid:123,songmid:'abc123',songname:track.title,singer:[{name:track.artist}],interval:10}]}}}));
 await turn();assert.equal(published.length,1);assert(!calls.some(c=>c.url.includes('musicu.fcg')));
});

test('a slow QQ lyric request is cancelled when verified NetEase words arrive',async()=>{
 const slow=deferred(),start=deferred(),f=fixture(),published=[];let slowSignal;
 const pending=fetchOnlineWordLyrics(track,{onWordsReady:d=>published.push(d),fetcher:async(url,init)=>{
  if(url.includes('musicu.fcg')){slowSignal=init.signal;start.resolve();return slow.promise;}
  if(url.includes('/lyric/')){await start.promise;return response(netWords);}
  return f.fetcher(url,init);
 }});
 const result=await pending;assert.equal(result.source.provider,'netease');assert(slowSignal.aborted);
 slow.resolve(response({code:0,request:{code:0,data:{lyric:xml}}}));await turn();assert.equal(published.length,1);
});

test('QQ winner preserves annotations and a late NetEase response cannot replace it',async()=>{
 const slow=deferred(),start=deferred(),f=fixture(),published=[];let slowSignal;
 const result=await fetchOnlineWordLyrics(track,{onWordsReady:d=>published.push(d),fetcher:async(url,init)=>{
  if(url.includes('/lyric/')){slowSignal=init.signal;start.resolve();return slow.promise;}
  if(url.includes('musicu.fcg'))await start.promise;
  return f.fetcher(url,init);
 }});
 assert.equal(result.source.provider,'qq');assert.equal(result.lines[0].translation,'Translation');assert.equal(result.lines[0].romanization,'ka na');assert(slowSignal.aborted);
 slow.resolve(response(netWords));await turn();assert.equal(published.length,1);assert.equal(published[0].source.provider,'qq');
});

test('an empty fast provider cannot win or cancel the other provider',async()=>{
 const slow=deferred(),f=fixture();let signal;
 const pending=fetchOnlineWordLyrics(track,{fetcher:async(url,init)=>{
  if(url.includes('search_for_qq_cp'))return response({data:{song:{list:[]}}});
  if(url.includes('/api/search/')){signal=init.signal;return slow.promise;}
  if(url.includes('/lyric/'))return response(netWords);
  return f.fetcher(url,init);
 }});
 await turn();assert(!signal.aborted);
 slow.resolve(response({result:{songs:[{id:456,name:track.title,artists:[{name:track.artist}],duration:10000}]}}));
 assert.equal((await pending).source.provider,'netease');
});

test('leaving a song aborts both pending searches without publishing',async()=>{
 const controller=new AbortController(),signals=[],published=[];
 const pending=fetchOnlineWordLyrics(track,{signal:controller.signal,onWordsReady:d=>published.push(d),fetcher:async(_url,init)=>{
  signals.push(init.signal);return new Promise((_resolve,reject)=>init.signal.addEventListener('abort',()=>reject(Error('cancelled'))));
 }});
 assert.equal(signals.length,2);controller.abort();assert.equal(await pending,null);assert(signals.every(s=>s.aborted));assert.deepEqual(published,[]);
});
test('QRC headers and kana annotation timing are not treated as sung lyric rows',()=>{
 const rows=qrcRows('<Lyric_1 LyricContent="[kana:注音(1000,200)]\n[1000,1000]甲(1000,500)乙(1500,500)"/>');
 assert.equal(rows.length,1);assert.equal(rows[0].text,'甲乙');assert.equal(qrcToLys(rows),'[0]甲(1000,500)乙(1500,500)');
});
test('QRC quoted text survives providers that do not escape internal quotes',()=>{
 const rows=qrcRows('<Lyric_1 LyricContent="[1000,500]say "hi"(1000,500)"/>');assert.equal(rows[0].text,'say "hi"');
});
test('the adapted music-lib decoder inflates an independently retained synthetic QRC vector',async()=>{
 const hex='ee7befb746f93831d42dcdf2e21f0d5d977de00c85449a7c535da3bcf1beb3ca54d5d801d40005b79dcb1205349d56e364c87123cb6aaa3b6e2af528bf8fc11fc178b7847bf69e600ddfd49206d291aa';
 assert.equal(await unpackQrc(hex),xml);
 await assert.rejects(unpackQrc('a'.repeat(256*1024+16)));
 await assert.rejects(unpackQrc('abcd'));
 assert.throws(()=>qrcRows('<!DOCTYPE Lyric><Lyric_1 LyricContent="x"/>'));
});
