import assert from 'node:assert/strict';import{test}from'node:test';import{build}from'esbuild';
const b=await build({stdin:{contents:'export * from "./apps/mobile/src/lyric-identity";export * from "./apps/mobile/src/online-lyrics";',resolveDir:process.cwd()},bundle:true,platform:'neutral',format:'cjs',write:false});const m={exports:{}};new Function('module','exports',b.outputFiles[0].text)(m,m.exports);
const {lyricNamesEquivalent,lyricArtistEquivalent,sameLyricContent,sameLyricEdition,fetchOnlineWordLyrics,matchingLyricTracks}=m.exports;
const doc=(texts,roma=[])=>({format:'text',timed:false,source:{text:''},lines:texts.map((text,i)=>({id:String(i),text,startMs:1000+i*1000,endMs:2000+i*1000,words:[],romanization:roma[i]}))});
const chinese=['風從遠方緩緩吹過清晨','我們沿著街道走向美好明天','星光照著寧靜的海岸','記憶慢慢變成新的故事','我在這裡聽見你的聲音','讓所有等待開出美麗的花'];
const simplified=['风从远方缓缓吹过清晨','我们沿着街道走向美好明天','星光照着宁静的海岸','记忆慢慢变成新的故事','我在这里听见你的声音','让所有等待开出美丽的花'];
const response=data=>({ok:true,headers:{get(){return null}},text:async()=>JSON.stringify(data)});
test('traditional/simplified and Mandarin artist spellings are comparison keys, not display replacements',()=>{
 assert(lyricNamesEquivalent('綠光','绿光'));assert(lyricArtistEquivalent('Sun Yan-Zi','孫燕姿',doc(chinese)));
 const reference=doc(chinese),original=JSON.stringify(reference);assert(sameLyricContent(reference,doc(simplified)));assert.equal(JSON.stringify(reference),original);
});
test('Japanese half-width kana, hiragana, romaji and long vowels can match',()=>{
 for(const [a,b]of[['ﾖﾙｼｶ','Yorushika'],['よるしか','ヨルシカ'],['Toukyou','トーキョー'],['Kyou','きょう']])assert(lyricNamesEquivalent(a,b),a+' / '+b);
 assert(!lyricNamesEquivalent('sakura','桜'),'kanji reading is never invented');
 assert(!lyricArtistEquivalent('Shan Tian','山田',doc(['ここで歌う日本語の歌詞'])),'Japanese kanji are not treated as Mandarin artist names');
});
test('Japanese authored romanization verifies identity while original lyrics stay original',()=>{
 const roma=['Kyou wa soredemo aruite yuku','Ashita no hikari wo sagashite','Kokoro ni nokoru yasashii koe','Yoru no mukou ni kimi ga iru','Nagai michi wo koete yukou','Kono uta wo zutto oboete'];
 const jp=['今日はそれでも歩いてゆく','明日の光を探して','心に残る優しい声','夜の向こうに君がいる','長い道を越えてゆこう','この歌をずっと覚えて'];
 const candidate=doc(jp,roma.map(s=>s.replace('Kyou','Kyō')));assert(sameLyricContent(doc(roma),candidate));assert.equal(candidate.lines[0].text,jp[0]);assert.equal(candidate.lines[0].romanization,'Kyō wa soredemo aruite yuku');
});
test('credits, one shared chorus and different lyrics cannot authorize an alias',()=>{
 assert(!sameLyricContent(doc(['作詞：作者之一','作曲：作者之二','Artist: Somebody','Hello','Green light']),doc(simplified)));
 assert(!sameLyricContent(doc(chinese),doc([simplified[0],...Array(10).fill('完全不同的另一首歌曲')])))
});
test('cross-language lookup still rejects live, TV, remaster, cover and different parts',()=>{
 for(const title of ['翻译歌名 (Live)','翻译歌名 TV size','翻译歌名 (Remastered)','翻译歌名 (Cover)'])assert(!sameLyricEdition('Translated Title',title));
 assert(!sameLyricEdition('A Song Pt.2','別名 Part 1'));assert(sameLyricEdition('A Song Pt.2','別名 Part 2'));
});
test('a lyric-verified translated title discovers a strict-duration QQ release without uploading lyrics',async()=>{
 const reference=doc(chinese),calls=[];const track={title:'Translated Title',artist:'Sun Yan-Zi',durationMs:10000};
 const qrc='<Lyric_1 LyricContent="'+simplified.map((text,i)=>`[${1000+i*1000},900]${text}(${1000+i*1000},900)`).join('\n')+'"/>';
 const result=await fetchOnlineWordLyrics(track,{reference,fetcher:async(url,init)=>{
  calls.push({url,body:init.body});
  if(url.includes('search_for_qq_cp'))return response({data:{song:{list:decodeURIComponent(url).includes('中文歌名')?[{songid:12,songmid:'mid12',songname:'中文歌名',singer:[{name:'孙燕姿'}],interval:10,albumname:'Album'}]:[]}}});
  if(url.includes('/api/search/'))return response({result:{songs:[{id:7,name:'中文歌名',artists:[{name:'孙燕姿'}],duration:12400,album:{name:'Album'}}]}});
  if(url.includes('/lyric/'))return response({code:200,lrc:{lyric:simplified.map((s,i)=>`[00:0${i+1}]${s}`).join('\n')}});
  return response({code:0,request:{code:0,data:{lyric:qrc}}});
 }});
 assert(result);assert.equal(result.source.provider,'qq');assert.equal(result.lines[0].text,simplified[0]);
 assert(!JSON.stringify(calls).includes(chinese[0]));assert(!JSON.stringify(calls).includes(encodeURIComponent(chinese[0])));
});
test('Japanese translated-title fallback consumes provider romaji but returns the Japanese word text',async()=>{
 const roma=['Kyou wa soredemo aruite yuku','Ashita no hikari wo sagashite','Kokoro ni nokoru yasashii koe','Yoru no mukou ni kimi ga iru','Nagai michi wo koete yukou','Kono uta wo zutto oboete'];
 const jp=['今日はそれでも歩いてゆく','明日の光を探して','心に残る優しい声','夜の向こうに君がいる','長い道を越えてゆこう','この歌をずっと覚えて'];
 const result=await fetchOnlineWordLyrics({title:'Yoru no Uta',artist:'Yorushika',durationMs:10000},{reference:doc(roma),fetcher:async url=>{
  if(url.includes('qq.com'))return response({data:{song:{list:[]}}});
  if(url.includes('/api/search/'))return response({result:{songs:[{id:10,name:'夜の歌',artists:[{name:'ヨルシカ'}],duration:10000,album:{name:'Album'}}]}});
  return response({code:200,yrc:{lyric:jp.map((s,i)=>`[${1000+i*1000},900](${1000+i*1000},900,0)${s}`).join('\n')},romalrc:{lyric:roma.map((s,i)=>`[00:0${i+1}]${s}`).join('\n')},tlyric:{lyric:simplified.map((s,i)=>`[00:0${i+1}]${s}`).join('\n')}});
 }});
 assert(result);assert.equal(result.lines[0].text,jp[0]);assert.equal(result.lines[0].romanization,roma[0]);assert.equal(result.lines[0].translation,simplified[0]);
});

test('catalog title and artist aliases cannot bypass duration or edition checks',()=>{
 const track={title:'Yoru no Uta',artist:'Yorushika',durationMs:10000};
 const row={id:'1',title:'夜の歌',titleAliases:['Yoru no Uta'],artists:['ヨルシカ'],album:'Album',durationMs:10000};
 assert.equal(matchingLyricTracks(track,[row]).length,1);
 for(const changed of [{title:'夜の歌 (Live)'},{title:'夜の歌 (TV size)'},{durationMs:12000},{artists:['別の歌手']}])assert.equal(matchingLyricTracks(track,[{...row,...changed}]).length,0);
});

test('mismatched lyric content and insufficient references never publish phonetic discoveries',async()=>{
 const track={title:'Translated Title',artist:'Sun Yan-Zi',durationMs:10000};
 for(const reference of [doc(chinese),doc(chinese.slice(0,2))]){
  const published=[],calls=[];
  const result=await fetchOnlineWordLyrics(track,{reference,onWordsReady:d=>published.push(d),fetcher:async url=>{
   calls.push(url);
   if(url.includes('qq.com'))return response({data:{song:{list:[]}}});
   if(url.includes('/api/search/'))return response({result:{songs:[{id:10,name:'中文歌名',artists:[{name:'孙燕姿'}],duration:10000}]}});
   return response({code:200,yrc:{lyric:Array.from({length:6},(_,i)=>`[${1000+i*1000},900](${1000+i*1000},900,0)完全不同的另一首歌曲${i}`).join('\n')}});
  }});
  assert.equal(result,null);assert.deepEqual(published,[]);
  if(reference.lines.length<6)assert(!calls.some(url=>url.includes('/lyric/')));
 }
});

test('a translated live release is rejected before downloading lyric evidence',async()=>{
 const published=[],calls=[];
 const result=await fetchOnlineWordLyrics({title:'Translated Title',artist:'Sun Yan-Zi',durationMs:10000},{reference:doc(chinese),onWordsReady:d=>published.push(d),fetcher:async url=>{
  calls.push(url);
  if(url.includes('qq.com'))return response({data:{song:{list:[]}}});
  return response({result:{songs:[{id:10,name:'中文歌名 (Live)',artists:[{name:'孙燕姿'}],duration:10000}]}});
 }});
 assert.equal(result,null);assert.deepEqual(published,[]);assert(!calls.some(url=>url.includes('/lyric/')));
});

test('translated annotation text cannot prove a Japanese original identity',()=>{
 const translated=doc(chinese),candidate=doc(Array(6).fill('これは別の曲の歌詞です'));
 candidate.lines.forEach((line,i)=>line.translation=chinese[i]);
 assert(!sameLyricContent(translated,candidate));
});

test('canonical catalog discovery overlaps local proof but resolved lyrics wait for verification',async()=>{
 let releaseProof;const proof=new Promise(resolve=>releaseProof=resolve),calls=[],published=[];
 const pending=fetchOnlineWordLyrics({title:'Translated Title',artist:'Sun Yan-Zi',durationMs:10000},{reference:doc(chinese),onWordsReady:d=>published.push(d),fetcher:async(url,init)=>{
  calls.push(url);
  if(url.includes('search_for_qq_cp'))return response({data:{song:{list:decodeURIComponent(url).includes('中文歌名')?[{songid:12,songmid:'mid12',songname:'中文歌名',singer:[{name:'孙燕姿'}],interval:10}]:[]}}});
  if(url.includes('/api/search/'))return response({result:{songs:[{id:7,name:'中文歌名',artists:[{name:'孙燕姿'}],duration:12400}]}});
  if(url.includes('/lyric/'))return proof;
  throw Error('No resolved lyric may be requested before proof');
 }});
 await new Promise(resolve=>setImmediate(resolve));
 assert(calls.some(url=>decodeURIComponent(url).includes('中文歌名')),'canonical metadata request starts before proof finishes');
 assert(!calls.some(url=>url.includes('musicu.fcg')));assert.deepEqual(published,[]);
 releaseProof(response({code:200,lrc:{lyric:Array(6).fill('完全不同的另一首歌曲').join('\n')}}));
 assert.equal(await pending,null);assert(!calls.some(url=>url.includes('musicu.fcg')));assert.deepEqual(published,[]);
});

test('a failed local proof cancels its still-pending speculative catalog request',async()=>{
 let speculativeSignal;
 const result=await fetchOnlineWordLyrics({title:'Translated Title',artist:'Sun Yan-Zi',durationMs:10000},{reference:doc(chinese),fetcher:async(url,init)=>{
  if(url.includes('search_for_qq_cp')){
   if(!decodeURIComponent(url).includes('中文歌名'))return response({data:{song:{list:[]}}});
   speculativeSignal=init.signal;return new Promise((_resolve,reject)=>init.signal.addEventListener('abort',()=>reject(Error('cancelled'))));
  }
  if(url.includes('/api/search/'))return response({result:{songs:[{id:7,name:'中文歌名',artists:[{name:'孙燕姿'}],duration:12400}]}});
  return response({code:200,lrc:{lyric:Array(6).fill('完全不同的另一首歌曲').join('\n')}});
 }});
 assert.equal(result,null);assert(speculativeSignal.aborted);
});
