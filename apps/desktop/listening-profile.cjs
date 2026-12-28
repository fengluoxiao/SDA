"use strict";
const defaults=Object.freeze({rear:1,height:1,bassDb:0,trebleDb:0,diffuseFieldTuning:false,perSourceDiffuseField:false});
const numericKeys=["rear","height","bassDb","trebleDb"];
function validate(value){
 if(!value || typeof value!=="object" || Array.isArray(value) || Object.keys(value).some(k=>!Object.hasOwn(defaults,k)) || !numericKeys.every(k=>Object.hasOwn(value,k)))throw Error("试听参数无效");
 for(const k of numericKeys){
  const n=value[k],direction=k==="rear"||k==="height";
  if(typeof n!=="number"||!Number.isFinite(n)||(direction?n<.5||n>1.5:n< -3||n>3))throw Error("试听参数超出范围");
 }
 for(const k of ["diffuseFieldTuning","perSourceDiffuseField"]){
  if(value[k]!==undefined&&typeof value[k]!=="boolean")throw Error("试听参数无效");
 }
 const diffuseFieldTuning=value.diffuseFieldTuning===true;
 // Accept the retired per-source preference so old profiles still load, but
 // never carry it into the current per-ear HRTF diffuse-field path.
 return {rear:value.rear,height:value.height,bassDb:value.bassDb,trebleDb:value.trebleDb,diffuseFieldTuning,perSourceDiffuseField:false};
}
function read(value){try{return validate(value);}catch{return {...defaults};}}
module.exports={defaults,validate,read};
