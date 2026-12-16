import {cpSync,mkdirSync,readFileSync,writeFileSync,existsSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {stageSharedExperiment} from './stage-shared-render-experiment.mjs';
const root=resolve(fileURLToPath(new URL('..',import.meta.url)));
const out=join(root,'apps/mobile/modules/sda-core/ios/Resources');
mkdirSync(out,{recursive:true});
cpSync(join(root,'apps/mobile/assets/hrtf-restored'),join(out,'hrtf-restored'),{recursive:true});
cpSync(join(root,'apps/mobile/rendering-presets.json'),join(out,'rendering-presets.json'));
const experimentPath=join(root,'apps/mobile/ios-experiments/active.json');
if (existsSync(experimentPath)) {
  const experiment=JSON.parse(readFileSync(experimentPath,'utf8'));
  stageSharedExperiment(join(out,'hrtf-restored'));
  cpSync(experimentPath,join(out,'ios-experiment.json'));
  console.log(`iOS TEST BUILD: ${experiment.id} (${experiment.directionCount} directions)`);
}
// Explicit iOS audition configuration; shared measured HRIRs stay identical.
const presets=JSON.parse(readFileSync(join(out,'rendering-presets.json'),'utf8'));
if (presets[0]?.iosDirectReflectionTrial === true) {
  for (const directory of ['hrtf-dense','hrtf']) {
    const path=join(out,'hrtf-restored',directory,'hrtf-set.json');
    const manifest=JSON.parse(readFileSync(path,'utf8'));
    manifest.processing.spatialCues=false;
    writeFileSync(path,JSON.stringify(manifest,null,2)+'\n');
  }
}
console.log('Staged and verified shared HRTF profile and matching speaker fallback');

cpSync(join(root,'crates/sda-native/tests/fixtures/ios-stereo-tones.m4a'),join(out,'ci-stereo-tones.m4a'));

cpSync(join(root,"packages/core/mpegh/fixtures/motion.mhas"),join(out,"ci-360ra.mhas"));

// Preserve decoder and normative-asset notices in the installed iOS bundle.
const vividNotices=join(out,"../Licenses/avs3a");
mkdirSync(vividNotices,{recursive:true});
cpSync(join(root,"vendor/avs3a/LICENSE"),join(vividNotices,"LICENSE"));
cpSync(join(root,"vendor/avs3a/assets/README.md"),join(vividNotices,"ASSET-NOTICES.md"));

const referenceNotices=join(out,'../Licenses/genelec-reference');mkdirSync(referenceNotices,{recursive:true});
for (const name of ['NOTICE.md','manifest.json']) cpSync(join(root,'apps/native-renderer/assets/genelec-reference',name),join(referenceNotices,name));
const xm5Notices=join(out,'../Licenses/sony-wh1000xm5');mkdirSync(xm5Notices,{recursive:true});
for (const name of ['NOTICE.md','LICENSE.txt','profile.json','AutoEq-oratory-ParametricEQ.txt','profile-document.json','profile.sdaheadphone']) cpSync(join(root,'apps/native-renderer/assets/sony-wh1000xm5',name),join(xm5Notices,name));

const lyricNotices=join(out,'../Licenses/accompanist-lyrics-core');mkdirSync(lyricNotices,{recursive:true});
for (const name of ['LICENSE.txt','NOTICE.md','provenance.json']) cpSync(join(root,'apps/mobile/src/vendor/accompanist-lyrics-core',name),join(lyricNotices,name));
const onlineLyricNotices=join(out,'../Licenses/music-lib');mkdirSync(onlineLyricNotices,{recursive:true});
for (const name of ['LICENSE.txt','NOTICE.md','FFLATE-LICENSE.txt']) cpSync(join(root,'apps/mobile/src/vendor/music-lib',name),join(onlineLyricNotices,name));
const identityNotices=join(out,'../Licenses/lyric-identity');mkdirSync(identityNotices,{recursive:true});
for (const name of ['NOTICE.md','provenance.json','WANAKANA-LICENSE.txt','OPENCC-LICENSE.txt','OPENCC-DATA-LICENSE.txt','PINYIN-LICENSE.txt','THIRD_PARTY_LICENSES.md']) cpSync(join(root,'apps/mobile/src/vendor/lyric-identity',name),join(identityNotices,name));
