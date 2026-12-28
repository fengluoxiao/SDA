const assert=require('node:assert/strict');
const fs=require('node:fs');
const os=require('node:os');
const path=require('node:path');
const zlib=require('node:zlib');
const crypto=require('node:crypto');
const library=require('../../apps/desktop/personal-hrtf-library.cjs');
const diffuseField=require('../../apps/desktop/personal-hrtf-diffuse-field.cjs');

const root=fs.mkdtempSync(path.join(os.tmpdir(),'sda-hrtf-diffuse-migration-'));
const previousHelper=process.env.SDA_DIFFUSE_FIELD_HELPER;
const previousLog=process.env.SDA_DIFFUSE_FIELD_TEST_LOG;
const store=path.join(root,'store');
const log=path.join(root,'helper.log');
const helper=path.join(root,'helper.cjs');
const id='personal-'+'a'.repeat(64);
const asset='az0_el0_dry.f32';
const manifest={
  schemaVersion:2,
  sampleRate:48000,
  completeSubject:true,
  personalSofaVersion:1,
  subjectId:id,
  source:{name:'Old personal profile',method:'imported-sofa'},
  processing:{
    preserveMeasurements:true,
  },
  positions:[{azimuth:0,elevation:0,dry:asset,wet:asset}],
};
const samples=Buffer.alloc(32);
for(let offset=0;offset<samples.length;offset+=4)samples.writeFloatLE(1,offset);
const payload={
  format:'sda-phrtf',
  version:1,
  name:'旧个人档案',
  createdAt:'2026-12-01T00:00:00.000Z',
  createdAtSource:'recorded',
  manifest,
  assessment:{fixture:true},
  files:[{
    name:asset,
    sha256:crypto.createHash('sha256').update(samples).digest('hex'),
    data:samples.toString('base64'),
  }],
};
const archive=path.join(root,'old.phrtf');
fs.writeFileSync(archive,zlib.gzipSync(Buffer.from(JSON.stringify(payload))));
const target=path.join(store,'hrtf-'+id);
fs.mkdirSync(target,{recursive:true});
fs.writeFileSync(path.join(target,asset),samples);
fs.writeFileSync(path.join(target,'hrtf-set.json'),JSON.stringify(manifest,null,2));
fs.writeFileSync(path.join(target,'assessment.json'),JSON.stringify(payload.assessment));
fs.writeFileSync(path.join(target,'profile-info.json'),JSON.stringify({
  name:payload.name,
  createdAt:payload.createdAt,
  createdAtSource:'recorded',
},null,2));
fs.writeFileSync(helper,`const fs=require('node:fs');
const canonical=value=>Array.isArray(value)?value.map(canonical):value&&typeof value==='object'?Object.fromEntries(Object.keys(value).sort().map(key=>[key,canonical(value[key])])):value;
const manifestPath=process.argv[2];
const manifest=JSON.parse(fs.readFileSync(manifestPath,'utf8'));
manifest.processing=manifest.processing||{};
manifest.processing.diffuseField=manifest.processing.diffuseField||{state:'unverified',preparation:'none',perEar:true};
manifest.processing.diffuseField.preparation='sda-hdf-dtf-v1';
manifest.processing.diffuseField.method='sda-hdf-dtf-v1';
manifest.processing.diffuseFieldFilter={
  schemaVersion:1,
  method:'sda-hdf-dtf-v1',
  sampleRate:48000,
  taps:257,
  left:[1],
  right:[1],
};
fs.writeFileSync(manifestPath,JSON.stringify(canonical(manifest),null,2));
fs.appendFileSync(process.env.SDA_DIFFUSE_FIELD_TEST_LOG,manifestPath+'\\n');
`);

try {
  process.env.SDA_DIFFUSE_FIELD_HELPER=helper;
  process.env.SDA_DIFFUSE_FIELD_TEST_LOG=log;

  library.importArchive(store,archive);
  const helperCalls=fs.readFileSync(log,'utf8').trim().split('\n');
  assert.deepEqual(helperCalls,[path.join(target,'hrtf-set.json')]);
  const migrated=JSON.parse(fs.readFileSync(path.join(target,'hrtf-set.json'),'utf8'));
  assert.deepEqual(migrated.processing.diffuseFieldFilter,{
    schemaVersion:1,
    method:'sda-hdf-dtf-v1',
    sampleRate:48000,
    taps:257,
    left:[1],
    right:[1],
  });
  assert.deepEqual(fs.readFileSync(path.join(target,asset)),samples);

  // Re-importing the same pre-migration archive remains idempotent after the
  // helper adds the derived filter to the installed manifest.
  library.importArchive(store,archive);
  assert.equal(fs.readFileSync(log,'utf8').trim().split('\n').length,1);
  assert.equal(library.info(store,id).name,'旧个人档案');

  const equalized=path.join(root,'equalized.json');
  fs.writeFileSync(equalized,JSON.stringify({
    processing:{diffuseField:{state:'publisher-equalized'}},
    source:{name:'SADIE II'},
  }));
  assert.equal(diffuseField.ensure(equalized),false);
  assert.equal(fs.readFileSync(log,'utf8').trim().split('\n').length,1);

  const explicitUnverified=path.join(root,'sadie-unverified.json');
  fs.writeFileSync(explicitUnverified,JSON.stringify({
    processing:{diffuseField:{state:'unverified',perEar:true}},
    source:{name:'SADIE II'},
  }));
  assert.equal(diffuseField.ensure(explicitUnverified),true);
  assert.equal(fs.readFileSync(log,'utf8').trim().split('\n').length,2);

  const changed=JSON.parse(JSON.stringify(payload));
  changed.manifest.source.name='Different profile';
  const changedArchive=path.join(root,'changed.phrtf');
  fs.writeFileSync(changedArchive,zlib.gzipSync(Buffer.from(JSON.stringify(changed))));
  assert.throws(()=>library.importArchive(store,changedArchive),/同 ID 档案内容不同/);

  console.log('Personal diffuse-field migration: existing legacy profile prepared once, re-import idempotent, publisher-equalized skipped, changed payload rejected.');
} finally {
  if(previousHelper===undefined)delete process.env.SDA_DIFFUSE_FIELD_HELPER;
  else process.env.SDA_DIFFUSE_FIELD_HELPER=previousHelper;
  if(previousLog===undefined)delete process.env.SDA_DIFFUSE_FIELD_TEST_LOG;
  else process.env.SDA_DIFFUSE_FIELD_TEST_LOG=previousLog;
  fs.rmSync(root,{recursive:true,force:true});
}
