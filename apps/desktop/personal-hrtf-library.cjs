const fs=require("node:fs"),path=require("node:path"),crypto=require("node:crypto"),zlib=require("node:zlib");
const {ensure:ensureDiffuseField}=require("./personal-hrtf-diffuse-field.cjs");
const gridSupport=require("./personal-hrtf-grid.cjs");
const ID=/^personal-[a-f0-9]{64}$/,ASSET=/^azm?\d+_elm?\d+_(?:dry|wet)\.f32$/;
const hash=b=>crypto.createHash("sha256").update(b).digest("hex");
function rootFor(store,id){if(typeof id!=="string"||!ID.test(id))throw new Error("无效档案 ID");return path.join(store,'hrtf-'+id);}
function cleanName(value){if(typeof value!=="string"||!value.trim()||value.trim().length>80||/[\x00-\x1f]/.test(value))throw new Error("档案名称需为 1–80 个字符");return value.trim();}
function validDate(value){return typeof value==='string'&&Number.isFinite(Date.parse(value))?new Date(value).toISOString():null;}
function info(store,id){const root=rootFor(store,id),manifest=JSON.parse(fs.readFileSync(path.join(root,'hrtf-set.json'),'utf8'));let metadata={};try{metadata=JSON.parse(fs.readFileSync(path.join(root,'profile-info.json'),'utf8'))}catch{}
 let assessment=null;try{assessment=JSON.parse(fs.readFileSync(path.join(root,'assessment.json'),'utf8'))}catch{}
 const recorded=validDate(metadata.createdAt)||validDate(assessment?.createdAt)||validDate(manifest.createdAt);
 const createdAt=recorded||fs.statSync(root).birthtime.toISOString();
 return {createdAt,createdAtSource:metadata.createdAtSource||(recorded?'recorded':'file'),id,name:metadata.name||manifest.source?.name||'个人 HRTF',directions:manifest.positions.length,method:manifest.source?.method||'imported-sofa',
  triangleSupport:manifest.triangleSupportFile===gridSupport.TRIANGLE_FILE&&Boolean(manifest.triangleSupportSha256),
  referenceSubject:manifest.source?.selection?.referenceSubject??manifest.source?.referenceSubject??null,
  selectionReason:manifest.source?.selection?.reason??null};}
function rename(store,id,name){const root=rootFor(store,id);const existing=info(store,id);const target=path.join(root,'profile-info.json'),temp=target+'.'+crypto.randomUUID()+'.tmp';
 fs.writeFileSync(temp,JSON.stringify({name:cleanName(name),createdAt:existing.createdAt,createdAtSource:existing.createdAtSource},null,2));fs.renameSync(temp,target);return info(store,id);}
function readPayload(store,id){const root=rootFor(store,id),manifest=JSON.parse(fs.readFileSync(path.join(root,'hrtf-set.json'),'utf8'));
 const names=[...new Set(manifest.positions.flatMap(p=>[p.dry,p.wet]))].sort(),files=[];let total=0;
 for(const name of names){if(!ASSET.test(name))throw new Error('档案资产路径无效');const b=fs.readFileSync(path.join(root,name));total+=b.length;if(total>64*1024*1024)throw new Error('档案超过 64 MB');files.push({name,sha256:hash(b),data:b.toString('base64')});}
 if(manifest.triangleSupportFile){if(manifest.triangleSupportFile!==gridSupport.TRIANGLE_FILE)throw new Error('档案三角支持路径无效');const b=fs.readFileSync(path.join(root,gridSupport.TRIANGLE_FILE));total+=b.length;if(total>64*1024*1024)throw new Error('档案超过 64 MB');files.push({name:gridSupport.TRIANGLE_FILE,sha256:hash(b),data:b.toString('base64')});}
 let assessment=null;try{assessment=JSON.parse(fs.readFileSync(path.join(root,'assessment.json'),'utf8'))}catch(e){if(e.code!=='ENOENT')throw e;}
 return {format:'sda-phrtf',version:1,name:info(store,id).name,createdAt:info(store,id).createdAt,createdAtSource:info(store,id).createdAtSource,manifest,assessment,files};}
function validate(payload){const m=payload?.manifest;
 if(payload?.format!=='sda-phrtf'||payload.version!==1||!m||!ID.test(m.subjectId)||m.sampleRate!==48000||m.completeSubject!==true
  ||!Array.isArray(m.positions)||m.positions.length<1||m.positions.length>4096||!Array.isArray(payload.files)||payload.files.length>8193)throw new Error('不支持的 pHRTF 档案');
 cleanName(payload.name);
 if(!((m.parametricHrtfVersion===1&&m.processing?.preserveSamples===true)||(m.personalSofaVersion===1&&m.processing?.preserveMeasurements===true)||(m.measuredProxyVersion===1&&m.processing?.preserveSamples===true)))throw new Error('未知个人 HRTF 处理格式');
 const files=new Map();let total=0,samples=0;
 for(const f of payload.files){const isTriangle=typeof f.name==='string'&&f.name===gridSupport.TRIANGLE_FILE;
  if(typeof f.name!=='string'||(!ASSET.test(f.name)&&!isTriangle)||files.has(f.name)||typeof f.data!=='string'||f.data.length>(isTriangle?5592408:174764)||f.data.length%4||!/^[A-Za-z0-9+/]*={0,2}$/.test(f.data))throw new Error('档案资产无效');
  const b=Buffer.from(f.data,'base64');total+=b.length;if(b.toString('base64')!==f.data||b.length<32||total>64*1024*1024||hash(b)!==f.sha256)throw new Error('响应数据损坏或校验失败');
  if(isTriangle){if(b.length>4*1024*1024)throw new Error('三角支持文件过大');}
  else{samples+=b.length;if(b.length%8||b.length>131072||samples>64*1024*1024)throw new Error('响应数据尺寸无效');for(let i=0;i<b.length;i+=4)if(!Number.isFinite(b.readFloatLE(i))||Math.abs(b.readFloatLE(i))>100)throw new Error('响应包含无效采样');}
  files.set(f.name,b);}
 const used=new Set();for(const p of m.positions){if(!Number.isFinite(p.azimuth)||Math.abs(p.azimuth)>360||!Number.isFinite(p.elevation)||Math.abs(p.elevation)>90
  ||typeof p.dry!=='string'||typeof p.wet!=='string'||!ASSET.test(p.dry)||!ASSET.test(p.wet)||!files.has(p.dry)||!files.has(p.wet))throw new Error('方向或响应文件缺失');used.add(p.dry);used.add(p.wet);}
 const triangleFile=m.triangleSupportFile,triangleDigest=m.triangleSupportSha256;
 if((triangleFile===undefined)!==(triangleDigest===undefined))throw new Error('三角支持清单字段不完整');
 if(triangleFile!==undefined){
  if(triangleFile!==gridSupport.TRIANGLE_FILE||!files.has(gridSupport.TRIANGLE_FILE))throw new Error('三角支持文件缺失');
  const bytes=files.get(gridSupport.TRIANGLE_FILE);
  if(hash(bytes)!==triangleDigest)throw new Error('三角支持摘要不匹配');
  const checked=gridSupport.validateSupport(bytes,m.positions);
  const provenance=m.processing?.triangleSupport;
  if(!provenance||provenance.version!==1||provenance.state!=='verified'
   ||provenance.method!==gridSupport.METHOD||provenance.file!==triangleFile
   ||provenance.sha256!==triangleDigest||provenance.azimuthSteps!==checked.azimuthSteps
   ||provenance.elevationSteps!==checked.elevationSteps||provenance.vertices!==checked.vertices
   ||provenance.faces!==checked.faces
   ||(provenance.reason!==undefined&&provenance.reason!==null))throw new Error('三角支持溯源信息不一致');
  used.add(gridSupport.TRIANGLE_FILE);
 }else{
  if(files.has(gridSupport.TRIANGLE_FILE))throw new Error('档案包含未声明的三角支持');
  const provenance=m.processing?.triangleSupport;
  if(provenance!==undefined&&(provenance?.version!==1||provenance?.state!=='unavailable'
   ||provenance?.method!==null||provenance?.file!==null||provenance?.sha256!==null
   ||provenance?.azimuthSteps!==null||provenance?.elevationSteps!==null
   ||provenance?.vertices!==null||provenance?.faces!==null
   ||provenance?.reason!=='positions-do-not-form-a-regular-lat-long-grid'))throw new Error('三角支持溯源信息不一致');
 }
 if(used.size!==files.size)throw new Error('档案包含未引用资产');return files;
}
function canonical(value){
 if(Array.isArray(value))return value.map(canonical);
 if(value&&typeof value==='object')return Object.fromEntries(Object.keys(value).sort().map(key=>[key,canonical(value[key])]));
 return value;
}
function comparableLegacyManifest(value,stripMigration){
 const copy=JSON.parse(JSON.stringify(value));
 if(!copy.processing||typeof copy.processing!=='object')copy.processing={};
 const hadFilter=Object.prototype.hasOwnProperty.call(copy.processing,'diffuseFieldFilter');
 if(stripMigration&&hadFilter){
  delete copy.processing.diffuseFieldFilter;
  const field=copy.processing.diffuseField;
  if(field&&typeof field==='object'&&field.state!=='publisher-equalized'){
   field.preparation='none';
   delete field.method;
  }
 }
 if(copy.processing.diffuseField===undefined){
  copy.processing.diffuseField={state:'unverified',preparation:'none',perEar:true};
 }else if(copy.processing.diffuseField&&typeof copy.processing.diffuseField==='object'&&
  (copy.processing.diffuseField.method===null||copy.processing.diffuseField.method===undefined)){
  delete copy.processing.diffuseField.method;
 }
 return canonical(copy);
}
function sameManifest(existing,incoming){
 if(incoming.processing&&Object.prototype.hasOwnProperty.call(incoming.processing,'diffuseFieldFilter')){
  return JSON.stringify(canonical(existing))===JSON.stringify(canonical(incoming));
 }
 return JSON.stringify(comparableLegacyManifest(existing,true))===JSON.stringify(comparableLegacyManifest(incoming,false));
}
function install(store,payload){const files=validate(payload),id=payload.manifest.subjectId,target=rootFor(store,id);fs.mkdirSync(store,{recursive:true});
 if(fs.existsSync(target)){const old=readPayload(store,id);if(!sameManifest(old.manifest,payload.manifest)||JSON.stringify(old.assessment)!==JSON.stringify(payload.assessment)||JSON.stringify(old.files)!==JSON.stringify(payload.files))throw new Error('同 ID 档案内容不同，未覆盖现有档案');ensureDiffuseField(path.join(target,'hrtf-set.json'));return info(store,id);}
 const temp=fs.mkdtempSync(path.join(store,'archive-'));try{for(const [name,b] of files)fs.writeFileSync(path.join(temp,name),b);
 fs.writeFileSync(path.join(temp,'hrtf-set.json'),JSON.stringify(payload.manifest,null,2));fs.writeFileSync(path.join(temp,'assessment.json'),JSON.stringify(payload.assessment));
 ensureDiffuseField(path.join(temp,'hrtf-set.json'));
 fs.writeFileSync(path.join(temp,'profile-info.json'),JSON.stringify({name:payload.name,createdAt:validDate(payload.createdAt)||validDate(payload.assessment?.createdAt)||new Date().toISOString(),createdAtSource:payload.createdAtSource==='file'?'file':'recorded'},null,2));fs.renameSync(temp,target);
 }finally{if(fs.existsSync(temp))fs.rmSync(temp,{recursive:true,force:true});}return info(store,id);}
function exportArchive(store,id,directory){if(typeof directory!=='string'||!path.isAbsolute(directory)||!fs.statSync(directory).isDirectory())throw new Error('请选择导出目录');
 const payload=readPayload(store,id);validate(payload);const data=zlib.gzipSync(Buffer.from(JSON.stringify(payload)),{level:6});
 const stem=payload.name.replace(/[<>:"/\\|?*\x00-\x1f]/g,'_').replace(/[. ]+$/,'').slice(0,70)||'personal-hrtf';
 for(let i=0;i<10000;i++){const file=path.join(directory,`SDA-${stem}${i?' ('+i+')':''}.phrtf`);try{fs.writeFileSync(file,data,{flag:'wx'});return {path:file};}catch(e){if(e.code!=='EEXIST')throw e;}}
 throw new Error('目录中同名档案过多');}
function importArchive(store,file){if(typeof file!=='string'||!path.isAbsolute(file)||path.extname(file).toLowerCase()!=='.phrtf')throw new Error('请选择 .phrtf 文件');
 const stat=fs.statSync(file);if(!stat.isFile()||stat.size>128*1024*1024)throw new Error('档案文件过大');
 const plain=zlib.gunzipSync(fs.readFileSync(file),{maxOutputLength:128*1024*1024});return install(store,JSON.parse(plain.toString('utf8')));}
function copy(store,id,name){const payload=readPayload(store,id);payload.name=cleanName(name);payload.createdAt=new Date().toISOString();payload.createdAtSource='recorded';payload.manifest.subjectId='personal-'+hash(crypto.randomUUID());return install(store,payload);}
module.exports={info,rename,copy,exportArchive,importArchive,validate};
