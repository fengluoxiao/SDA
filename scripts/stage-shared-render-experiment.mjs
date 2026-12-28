import { existsSync, readFileSync, mkdirSync, copyFileSync } from 'node:fs';
import { resolve, join, dirname, basename } from 'node:path';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const hash=b=>createHash('sha256').update(b).digest('hex');
const DIFFUSE_FIELD_METHOD='sda-hdf-dtf-v1';
const DIFFUSE_FIELD_TAPS=257;
const DIFFUSE_FIELD_SAMPLE_RATE=48000;
const SHA256_HEX=/^[a-f0-9]{64}$/;
const SHARED_CLARITY_SOURCE_MARKER='Shared HRTFHQ clarity profile v1';
const SHARED_CLARITY_RECIPE=join(root,'apps/native-renderer/assets/shared-clarity/recipe.json');
// Staging recomputes the raw HRIR digest in Node and pins the approved
// platform-independent prepared-source digest; the package verifiers
// recompute both byte-for-byte.
const MEASURED_RAW_SOURCE_SHA256={
 'hrtf/17':'4721705ffbca227d8294b994f11b3e38dc923a6c1ea6b7d248b2b7f6e4dd0aa6',
 'hrtf-dense/542':'ce147087bdb35cfe93dc8f3b6dea54cabd370acd171b37c304fce3fa913f1cec',
};
const MEASURED_PREPARED_SOURCE_SHA256={
 'hrtf/17':'11b986357d3561a2a93a399ef6204efda36d7988a8ae6c2b970d604324e0de30',
 'hrtf-dense/542':'b1c14a3d00be1e9225b20ae61614374e511df4303324b195a7e43ebd722ba4ed',
};
export function validateDiffuseFieldFilter(manifest,{requireUnverified=true,expectedSampleRate=DIFFUSE_FIELD_SAMPLE_RATE}={}) {
 const field=manifest.processing?.diffuseField;
 const filter=manifest.processing?.diffuseFieldFilter;
 const validState=requireUnverified
  ? field?.state==='unverified'
  : field?.state==='unverified' || field?.state==='not-equalized';
 const validSampleRate=Number.isInteger(expectedSampleRate) && expectedSampleRate>0;
 const validCoefficients=values=>Array.isArray(values) && values.length===DIFFUSE_FIELD_TAPS
  && values.every(value=>typeof value==='number' && Number.isFinite(Math.fround(value)));
 const validDigest=value=>typeof value==='string' && SHA256_HEX.test(value);
 if(!validState || field?.preparation!==DIFFUSE_FIELD_METHOD
  || field?.method!==DIFFUSE_FIELD_METHOD || field?.perEar!==true
  || filter?.schemaVersion!==1 || filter?.method!==DIFFUSE_FIELD_METHOD
  || !validSampleRate || filter?.sampleRate!==expectedSampleRate || manifest.sampleRate!==expectedSampleRate
  || filter?.taps!==DIFFUSE_FIELD_TAPS
  || !validCoefficients(filter?.left) || !validCoefficients(filter?.right)
  || !validDigest(filter?.sourceSha256) || !validDigest(filter?.filterSha256))
  throw Error('Measured response diffuse-field filter metadata mismatch');
 const coefficients=Buffer.alloc(DIFFUSE_FIELD_TAPS*2*4);
 for(const [ear,values] of [[0,filter.left],[1,filter.right]]) for(let i=0;i<DIFFUSE_FIELD_TAPS;i++)
  coefficients.writeFloatLE(values[i],(ear*DIFFUSE_FIELD_TAPS+i)*4);
 if(hash(Buffer.concat([Buffer.from(`${DIFFUSE_FIELD_METHOD}\0`),coefficients]))!==filter.filterSha256)
  throw Error('Measured response diffuse-field filter hash mismatch');
}
export function preparedHrtfRawSourceSha256(manifest,source) {
 const digest=createHash('sha256');
 digest.update(Buffer.from('sda-hrtf-dfe-source-v1\0'));
 const count=Buffer.alloc(8),azimuth=Buffer.alloc(8),elevation=Buffer.alloc(8),samples=Buffer.alloc(8);
 count.writeBigUInt64LE(BigInt(manifest.positions.length));digest.update(count);
 for(const position of manifest.positions) {
  azimuth.writeDoubleLE(position.azimuth);elevation.writeDoubleLE(position.elevation);
  digest.update(azimuth);digest.update(elevation);
  for(const kind of ['dry','wet']) {
   if(!safeAssetName(position[kind]))throw Error('Invalid response path or wet response');
   const data=readFileSync(join(source,position[kind]));
   if(data.length<8||data.length%8!==0)throw Error('Invalid packed stereo HRIR');
   samples.writeBigUInt64LE(BigInt(data.length/4));digest.update(samples);digest.update(data);
  }
 }
 return digest.digest('hex');
}
export function normalizedRecipeSha256(recipe) {
 const input=Buffer.isBuffer(recipe)?recipe:Buffer.from(recipe);
 const normalized=Buffer.allocUnsafe(input.length);
 let length=0;
 for(let index=0;index<input.length;index++) {
  if(input[index]===0x0d && input[index+1]===0x0a)continue;
  normalized[length++]=input[index];
 }
 return createHash('sha256').update(normalized.subarray(0,length)).digest();
}
export function preparedHrtfSourceSha256(manifest,source,{recipePath=SHARED_CLARITY_RECIPE}={}) {
 const clarity=manifest.sharedClarityVersion===1;
 const digest=createHash('sha256');
 if(clarity) {
  if(!Number.isInteger(manifest.sampleRate)||manifest.sampleRate<=0||manifest.sampleRate>0xffffffff)
   throw Error('Invalid HRTF sampleRate');
  digest.update(Buffer.from('sda-hrtf-dfe-source-v2\0'));
  digest.update(Buffer.from(`${SHARED_CLARITY_SOURCE_MARKER}\0`));
  digest.update(normalizedRecipeSha256(readFileSync(recipePath)));
  const sampleRate=Buffer.alloc(4);sampleRate.writeUInt32LE(manifest.sampleRate);digest.update(sampleRate);
 } else {
  digest.update(Buffer.from('sda-hrtf-dfe-source-v1\0'));
 }
 const count=Buffer.alloc(8),azimuth=Buffer.alloc(8),elevation=Buffer.alloc(8),samples=Buffer.alloc(8);
 count.writeBigUInt64LE(BigInt(manifest.positions.length));digest.update(count);
 for(const position of manifest.positions) {
  azimuth.writeDoubleLE(position.azimuth);elevation.writeDoubleLE(position.elevation);
  digest.update(azimuth);digest.update(elevation);
  for(const kind of ['dry','wet']) {
   if(!safeAssetName(position[kind]))throw Error('Invalid response path or wet response');
   const data=readFileSync(join(source,position[kind]));
   if(data.length<8||data.length%8!==0)throw Error('Invalid packed stereo HRIR');
   samples.writeBigUInt64LE(BigInt(data.length/4));digest.update(samples);digest.update(data);
  }
 }
 return digest.digest('hex');
}
function safeAssetName(name) {
 return typeof name==='string' && name.length>0 && basename(name)===name && !name.includes('\\') && !name.includes(':') && !name.includes('\0') && name!=='.' && name!=='..';
}
export function validateMeasuredDiffuseFieldSource(manifest,source) {
 const key=`${basename(source)}/${manifest.positions.length}`;
 const expectedRaw=MEASURED_RAW_SOURCE_SHA256[key],expectedPrepared=MEASURED_PREPARED_SOURCE_SHA256[key];
 if(!expectedRaw||!expectedPrepared)throw Error(`Unknown measured diffuse-field source profile: ${key}`);
 if(preparedHrtfRawSourceSha256(manifest,source)!==expectedRaw)
  throw Error('Measured response source HRIRs do not match the approved diffuse-field source');
 if(preparedHrtfSourceSha256(manifest,source)!==expectedPrepared)
  throw Error('Measured response prepared sourceSha256 mismatch');
 const filter=manifest.processing?.diffuseFieldFilter;
 if(filter?.sourceSha256!==expectedPrepared)
  throw Error('Measured response diffuse-field sourceSha256 mismatch');
}
export function activeExperiment() {
 const path=join(root,'apps/mobile/ios-experiments/active.json');
 if(!existsSync(path)) return null;
 const experiment=JSON.parse(readFileSync(path,'utf8'));
 const legacy=join(root,'apps/mobile/ios-experiments');
 const supported={
  'horizontal-support-218-v1':[218,join(legacy,'horizontal-support')],
  'fullheight-triangle-commonphase-542-v1':[542,join(legacy,'fullheight-combined')],
  'apple-hrtfhq-542-v1':[542,join(root,'assets/hrtf/apple-hrtfhq-v1')],
 };
 const config=supported[experiment.id];
 if(!config || experiment.directionCount!==config[0]) throw Error('Unknown shared rendering profile');
 const measured=experiment.id==='apple-hrtfhq-542-v1';
 return {experiment,measured,source:join(config[1],'hrtf-dense'),
  fallbackSource:measured?join(config[1],'hrtf'):join(root,'apps/mobile/assets/hrtf-restored/hrtf')};
}
function validateFamily(source,active,dense) {
 const {experiment,measured}=active;
 const manifest=JSON.parse(readFileSync(join(source,'hrtf-set.json'),'utf8'));
 const count=dense?experiment.directionCount:17;
 if(manifest.positions.length!==count || manifest.sampleRate!==48000) throw Error('HRTF topology mismatch');
 if(measured) {
  if(experiment.measuredResponseVersion!==3 || experiment.sharedDepthVersion!==1 || experiment.sharedClarityVersion!==1 || experiment.sharedReferenceVersion!==1) throw Error("Measured depth selection mismatch");
  if(manifest.sharedRenderProfile!==experiment.id || manifest.subjectId!=='apple-public-hrtfhq'
    || manifest.measuredResponseVersion!==3 || manifest.sharedDepthVersion!==1 || manifest.sharedClarityVersion!==1 || manifest.sharedReferenceVersion!==1 || manifest.calibrationVersion!==undefined || manifest.completeSubject!==true
    || manifest.processing?.preserveMeasurements!==true || manifest.processing?.calibrated!==true
    || manifest.processing?.historicalInterpolation!==false || manifest.processing?.spatialCues!==false
    || manifest.processing?.frontEarIsolation!==false || manifest.processing?.mobileDirectOnly!==false)
    throw Error('Measured response policy mismatch');
  validateDiffuseFieldFilter(manifest);
  validateMeasuredDiffuseFieldSource(manifest,source);
 } else if(dense && (manifest.iosExperiment!==experiment.id || manifest.processing?.spatialCues!==true)) {
  throw Error('Experimental manifest mismatch');
 }
 if(dense) for(const key of ['historicalInterpolationMode','historicalInterpolation','spatialCueWindow','spatialCues','frontEarIsolation']) {
  if(experiment[key]!==undefined && manifest.processing?.[key]!==experiment[key]) throw Error(`Approved render policy mismatch: ${key}`);
 }
 const files=new Set(['hrtf-set.json']);
 const coordinates=new Set(manifest.positions.map(p=>`${p.azimuth}/${p.elevation}`));
 if(coordinates.size!==count) throw Error('Duplicate HRTF directions');
 for(const p of manifest.positions) for(const kind of ['dry','wet']) {
  if(!safeAssetName(p[kind]) || p.wet!==p.dry) throw Error('Invalid response path or wet response');
  const data=readFileSync(join(source,p[kind]));
  if(data.length!==4096 || hash(data)!==p.assets?.[kind]?.sha256) throw Error('Response hash mismatch');
  for(let i=0;i<data.length;i+=4) if(!Number.isFinite(data.readFloatLE(i))) throw Error('Non-finite HRTF response');
  files.add(p[kind]);
 }
 if(dense && count===542) {
  const horizontal=JSON.parse(readFileSync(join(root,'apps/mobile/ios-experiments/horizontal-support/hrtf-dense/hrtf-set.json'),'utf8'));
  if(horizontal.positions.length!==218 || horizontal.positions.some(p=>!coordinates.has(`${p.azimuth}/${p.elevation}`)))
   throw Error('Combined renderer must include all218 directions');
  if(manifest.triangleSupportFile!=='triangle-grid.json') throw Error('Combined triangle algorithm not enabled');
  const data=readFileSync(join(source,'triangle-grid.json'));
  if(hash(data)!==experiment.triangleSupportSha256) throw Error('Triangle grid hash mismatch');
  const grid=JSON.parse(data);
  if(JSON.stringify(grid.positions)!==JSON.stringify(manifest.positions.map(({azimuth,elevation})=>({azimuth,elevation})))) throw Error('Triangle order mismatch');
  files.add('triangle-grid.json');
 }
 return files;
}
export function stageSharedExperiment(destination) {
 const active=activeExperiment();if(!active)return null;
 // Validate both families before copying, including all response hashes.
 const families=[['hrtf-dense',active.source,true],['hrtf',active.fallbackSource,false]];
 const validated=families.map(([name,source,dense])=>[name,source,validateFamily(source,active,dense)]);
 for(const [name,source,files] of validated) {
  mkdirSync(join(destination,name),{recursive:true});
  for(const file of files) copyFileSync(join(source,file),join(destination,name,file));
 }
 copyFileSync(join(root,'apps/mobile/ios-experiments/active.json'),join(destination,'render-experiment.json'));
 verifySharedExperiment(destination);return active.experiment;
}
export function verifySharedExperiment(destination) {
 const active=activeExperiment();if(!active)return;
 for(const [name,source,dense] of [['hrtf-dense',active.source,true],['hrtf',active.fallbackSource,false]]) {
  for(const file of validateFamily(source,active,dense))
   if(!readFileSync(join(source,file)).equals(readFileSync(join(destination,name,file)))) throw Error(`Staged profile mismatch: ${name}/${file}`);
 }
 const expected=readFileSync(join(root,'apps/mobile/ios-experiments/active.json'));
 if(!expected.equals(readFileSync(join(destination,'render-experiment.json')))) throw Error('Missing or mismatched rendering profile marker');
}
if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
 if(!process.argv[2])throw Error('Specify destination HRTF family directory');
 const selected=stageSharedExperiment(resolve(process.argv[2]));
 console.log(selected?`Verified shared rendering profile: ${selected.id}`:'No shared rendering profile selected');
}
