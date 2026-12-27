"use strict";
const defaults=Object.freeze({rear:1,height:1,bassDb:0,trebleDb:0,diffuseFieldTuning:false});
const numericKeys=["rear","height","bassDb","trebleDb"];
function validate(value){
 if(!value || typeof value!=="object" || Array.isArray(value) || Object.keys(value).some(k=>!Object.hasOwn(defaults,k)) || !numericKeys.every(k=>Object.hasOwn(value,k)))throw Error("试听参数无效");
 for(const k of numericKeys){
  const n=value[k],direction=k==="rear"||k==="height";
  if(typeof n!=="number"||!Number.isFinite(n)||(direction?n<.5||n>1.5:n< -3||n>3))throw Error("试听参数超出范围");
 }
 if(value.diffuseFieldTuning!==undefined&&typeof value.diffuseFieldTuning!=="boolean")throw Error("试听参数无效");
 return {rear:value.rear,height:value.height,bassDb:value.bassDb,trebleDb:value.trebleDb,diffuseFieldTuning:value.diffuseFieldTuning===true};
}
function read(value){try{return validate(value);}catch{return {...defaults};}}
module.exports={defaults,validate,read};
