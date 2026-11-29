import assert from 'node:assert/strict';
import {test} from 'node:test';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {runInNewContext} from 'node:vm';
import {build} from 'esbuild';

const result = await build({entryPoints:['apps/mobile/src/mobile-lyrics.ts','apps/mobile/src/lyric-karaoke.ts'],bundle:true,platform:'neutral',format:'cjs',outdir:'unused',write:false});
const load = code => { const module={exports:{}};runInNewContext(code,{module,exports:module.exports});return module.exports; };
const {parseLyrics}=load(result.outputFiles.find(file=>file.path.endsWith('mobile-lyrics.js')).text);
const {karaokeWordRanges}=load(result.outputFiles.find(file=>file.path.endsWith('lyric-karaoke.js')).text);
const plain=value=>JSON.parse(JSON.stringify(value));
const parse=text=>parseLyrics({text});

test('the actual upstream compiled parser runs without DOM, Node APIs, a network or another JS engine',()=>{
 const doc=parse('[12580,3470](12580,250,0)难(12830,300,0)以');
 assert.equal(doc.format,'yrc');assert.equal(doc.lines[0].text,'难以');
 assert.deepEqual(plain(doc.lines[0].words.map(word=>[word.startMs,word.endMs])),[[12580,12830],[12830,13130]]);
});
test('square-bracket enhanced LRC preserves the first syllable and the authored end marker',()=>{
 const doc=parse('[00:03.000][00:03.000]风[00:03.500]吹[00:04.000]过[00:06.000]');
 assert.equal(doc.lines.length,1);assert.equal(doc.lines[0].text,'风吹过');
 assert.deepEqual(plain(karaokeWordRanges(doc.lines[0]).map(word=>[word.startMs,word.endMs])),[[3000,3500],[3500,4000],[4000,6000]]);
});
test('an implicit first word and the last word use actual line boundaries, including zero padding and offset',()=>{
 const doc=parse('[offset:100]\n[0:03,0]风[0:03,5]吹[0:4]过\n[00:6.000]下一句');
 assert.equal(doc.lines[0].text,'风吹过');
 assert.deepEqual(plain(doc.lines[0].words.map(word=>[word.startMs,word.endMs])),[[2900,3400],[3400,3900],[3900,5900]]);
});
test('ordinary repeated refrain timestamps remain repeated lines, while bilingual enhanced rows pair exactly',()=>{
 const doc=parse('[00:03][00:09]<00:03>风<00:04>吹<00:05>\n[00:03]Wind blows\n[00:09]Wind blows');
 assert.deepEqual(plain(doc.lines.map(line=>[line.startMs,line.text,line.translation])),[[3000,'风吹','Wind blows'],[9000,'风吹','Wind blows']]);
});
test('nearby rows and simultaneous opposing voices are never collapsed into false translations',()=>{
 for(const text of ['[00:01]<00:01>甲<00:02>\n[00:01.1]<00:01.1>乙<00:02>','[00:01]v1:<00:01>甲<00:02>\n[00:01]v2:<00:01>乙<00:02>']) {
  const doc=parse(text);assert.equal(doc.lines.length,2);assert.equal(doc.lines[0].text,'甲');assert.equal(doc.lines[1].text,'乙');
  assert.equal(doc.lines[0].translation,undefined);assert.equal(doc.lines[1].translation,undefined);
 }
 const duet=parse('[00:01]v1:<00:01>甲<00:02>\n[00:01]v2:<00:01>乙<00:02>');
 assert.deepEqual(plain(duet.lines.map(line=>line.alignment)),['left','right']);
});
test('background syllables retain a separate clock and no voice label is inserted in the text',()=>{
 const line=parse('[0:1]<0:1>主<0:2>\n[bg:<0:1.5>和<0:2>声<0:2.5>]').lines[0];
 assert.equal(line.text,'主');assert.equal(line.background[0].text,'和声');
 assert.deepEqual(plain(line.background[0].words.map(word=>[word.startMs,word.endMs])),[[1500,2000],[2000,2500]]);
});
test('Chinese/Japanese Lyricify syllables are detected even without Latin letters',()=>{
 const doc=parse('[2]日本(1000,500)語(1500,800)');
 assert.equal(doc.format,'lys');assert.equal(doc.lines[0].text,'日本語');assert.equal(doc.lines[0].alignment,'right');
 assert.deepEqual(plain(doc.lines[0].words.map(word=>[word.startMs,word.endMs])),[[1000,1500],[1500,2300]]);
});
test('text KRC and relative YRC timings keep their authored offsets and durations',()=>{
 const krc=parse('[3000,2000]<0,500,0>你<500,1500,0>好');
 assert.equal(krc.format,'krc');assert.deepEqual(plain(krc.lines[0].words.map(word=>[word.startMs,word.endMs])),[[3000,3500],[3500,5000]]);
 const yrc=parse('[3000,2000](0,500,0)你(500,1500,0)好');
 assert.deepEqual(plain(yrc.lines[0].words.map(word=>[word.startMs,word.endMs])),[[3000,3500],[3500,5000]]);
});
test('untimed punctuation between TTML syllables does not disable every word highlight',()=>{
 const line=parse('<tt xmlns:itunes="http://music.apple.com/lyric"><body><p begin="1" end="3">“<span begin="1" end="2">你</span>，<span begin="2" end="3">好</span>！”</p></body></tt>').lines[0];
 assert.equal(line.text,'“你，好！”');
 const ranges=karaokeWordRanges(line);assert.equal(ranges.length,2);
 assert.deepEqual(plain(ranges.map(word=>[line.text.slice(word.from,word.to),word.startMs,word.endMs])),[['你',1000,2000],['好',2000,3000]]);
 assert.equal(karaokeWordRanges({...line,text:'“你，错！”'}).length,0,'different sung text must not get fabricated timings');
});
test('generated third-party code and bridge inputs match their pinned provenance and license',()=>{
 const dir='apps/mobile/src/vendor/accompanist-lyrics-core/';
 const info=JSON.parse(readFileSync(dir+'provenance.json','utf8'));
 const sha=path=>createHash('sha256').update(readFileSync(path)).digest('hex');
 assert.equal(info.version,'0.5.1');assert.equal(info.generatedSha256,sha(dir+'index.js'));
 for(const [path,digest] of Object.entries(info.inputs))assert.equal(sha(path),digest,path);
 assert(readFileSync(dir+'LICENSE.txt','utf8').includes('Apache License'));
});
