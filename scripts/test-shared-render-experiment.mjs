import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,writeFileSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,sep,basename} from 'node:path';
import {stageSharedExperiment,verifySharedExperiment,activeExperiment,validateMeasuredDiffuseFieldSource,normalizedRecipeSha256,preparedHrtfSourceSha256} from './stage-shared-render-experiment.mjs';
const temporary=mkdtempSync(join(tmpdir(),'sda-shared-experiment-'));
try {
 assert.deepEqual(
  normalizedRecipeSha256(Buffer.from('{\r\n  "points": []\r\n}\r\n')),
  normalizedRecipeSha256(Buffer.from('{\n  "points": []\n}\n')),
  'recipe digest must normalize CRLF to LF',
 );
 assert.equal(
  normalizedRecipeSha256(readFileSync('apps/native-renderer/assets/shared-clarity/recipe.json')).toString('hex'),
  '2f1e82a43e5f1569814e169dbd798bc03d1c5abd136e3d2775bf0dc959252325',
  'shared-clarity recipe digest changed',
 );
 const roots=['ios','android','windows','macos'].map(name=>join(temporary,name));
 for(const root of roots) {
  const selected=stageSharedExperiment(root);assert.equal(selected.id,activeExperiment().experiment.id);
  verifySharedExperiment(root);
 }
 for(const name of ['hrtf-dense/hrtf-set.json','hrtf-dense/triangle-grid.json','hrtf/hrtf-set.json']) {
  for(const root of roots.slice(1))assert.deepEqual(readFileSync(join(root,name)),readFileSync(join(roots[0],name)));
 }
 const manifest=JSON.parse(readFileSync(join(roots[0],'hrtf-dense/hrtf-set.json'),'utf8'));
 const horizontal=JSON.parse(readFileSync('apps/mobile/ios-experiments/horizontal-support/hrtf-dense/hrtf-set.json','utf8'));
 const coordinates=new Set(manifest.positions.map(p=>`${p.azimuth}/${p.elevation}`));
 assert.equal(coordinates.size,542);
 for(const p of horizontal.positions)assert(coordinates.has(`${p.azimuth}/${p.elevation}`),'218direction missing from combined renderer');
 assert.equal(manifest.processing.spatialCues,activeExperiment().experiment.spatialCues ?? true);
 if(activeExperiment().measured) {
  assert.equal(manifest.subjectId,"apple-public-hrtfhq");
  const fallback=JSON.parse(readFileSync(join(roots[0],"hrtf/hrtf-set.json"),"utf8"));
  assert.equal(fallback.subjectId,manifest.subjectId);
  assert.equal(fallback.measuredResponseVersion,3);
  assert.equal(fallback.sharedClarityVersion,1);
  assert.equal(manifest.sharedClarityVersion,1);
  assert.equal(preparedHrtfSourceSha256(manifest,join(roots[0],'hrtf-dense')),'b1c14a3d00be1e9225b20ae61614374e511df4303324b195a7e43ebd722ba4ed');
  assert.equal(preparedHrtfSourceSha256(fallback,join(roots[0],'hrtf')),'11b986357d3561a2a93a399ef6204efda36d7988a8ae6c2b970d604324e0de30');
  assert.equal(manifest.sharedReferenceVersion,1);assert.equal(fallback.sharedReferenceVersion,1);
  assert.equal(activeExperiment().experiment.userFacingName,"SDA Spatial");
  assert.equal(fallback.sharedDepthVersion,1);
  assert.equal(manifest.processing.frontEarIsolation,false);
  const tamperedSource=structuredClone(manifest);
  tamperedSource.processing.diffuseFieldFilter.sourceSha256='0'.repeat(64);
  assert.throws(()=>validateMeasuredDiffuseFieldSource(tamperedSource,join(roots[0],'hrtf-dense')),/sourceSha256 mismatch/);
 }
 assert.equal(manifest.triangleSupportFile,'triangle-grid.json');
 writeFileSync(join(roots[0],'hrtf-dense',manifest.positions[0].dry),'broken');
 assert.throws(()=>verifySharedExperiment(roots[0]),/mismatch/);
 const read=p=>readFileSync(p,'utf8');
 assert.match(read('scripts/prepare-ios-assets.mjs'),/stageSharedExperiment/);
 assert.match(read('apps/mobile/android/app/build.gradle'),/stage-shared-render-experiment.mjs/);
 assert.match(read('scripts/build-native-renderer.mjs'),/stageSharedExperiment\(hrtfDestination\)/);
 assert.match(read('apps/desktop/package.json'),/"from": "native-renderer"/);
 assert.match(read('.github/workflows/release.yml'),/Build native components and package DMG[\s\S]*?node scripts\/build-native-renderer.mjs/);
 console.log('Shared experiment:4staged layouts byte-identical, fallback+triangle verified, corruption rejected; packaging entry contracts passed. Not4built artifacts.');
} finally {
 const target=realpathSync(temporary),parent=realpathSync(tmpdir());
 assert(target.startsWith(parent+sep)&&basename(target).startsWith('sda-shared-experiment-'),'Refuse cleanup outside the test temporary directory');
 rmSync(target,{recursive:true,force:true});
}
