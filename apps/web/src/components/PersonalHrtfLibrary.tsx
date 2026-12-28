import {useEffect,useState} from "react";
import {createPortal} from "react-dom";
import {MediaPicker} from "./MediaPicker";
import type {PersonalHrtfRecommendation} from "../vite-env";
type Entry={id:string;name:string;directions:number;method:string;createdAt?:string;createdAtSource?:string};
const recommendationMethods:Record<string,string>={
 "anthropometric-feature-match-v1":"人体测量特征匹配",
 "explicit-reference-subject":"明确指定的参考受试者",
 "prior-subjective-selection":"历史主观选择回退",
 "neutral-default-subject":"中性默认回退",
};
function recommendationStatus(recommendation:PersonalHrtfRecommendation){
 if(recommendation.method==="anthropometric-feature-match-v1")return `特征匹配置信度 ${Math.round(recommendation.confidence*100)}%`;
 if(recommendation.method==="explicit-reference-subject")return "明确指定的参考受试者（非实测匹配）";
 if(recommendation.method==="prior-subjective-selection")return "历史主观回退（非实测匹配）";
 return "默认回退（非实测匹配）";
}
function recommendationLimitation(code:string){
 if(code==="bank-anthropometric-features-unavailable")return "内置受试者库缺少人体测量特征";
 if(code==="listener-anthropometric-features-not-supplied")return "未提供可比较的人体测量特征";
 if(code==="explicit-reference-subject-not-feature-matched")return "这是明确指定的参考受试者，未经过特征匹配";
 if(code==="prior-selection-is-subjective-not-an-ear-measurement")return "依据此前主观选择，并非耳部实测匹配";
 if(code==="neutral-default-has-no-listener-specific-evidence")return "中性默认回退，没有针对该听者的证据";
 if(code==="catalog-features-describe-bank-subjects-not-validated-listener-measurements")return "目录特征描述内置受试者，不代表已验证当前听者测量";
 if(code.startsWith("ignored-out-of-range-features:"))return `已忽略超出范围的特征：${code.slice("ignored-out-of-range-features:".length)}`;
 if(code.startsWith("incompatible-candidates:"))return `不兼容候选已排除：${code.slice("incompatible-candidates:".length)}`;
 if(code.startsWith("bank-features-missing:"))return `受试者库缺少这些特征：${code.slice("bank-features-missing:".length)}`;
 if(code.startsWith("selected-feature-coverage:"))return `选中候选的特征覆盖率为 ${Math.round(Number(code.slice("selected-feature-coverage:".length))*100)}%`;
 if(code.startsWith("requested-reference-subject-unavailable:"))return `指定的参考受试者不可用，已回退：${code.slice("requested-reference-subject-unavailable:".length)}`;
 if(code.startsWith("requested-prior-selection-unavailable:"))return `此前选择的受试者不可用，已重新选择：${code.slice("requested-prior-selection-unavailable:".length)}`;
 return `其他限制：${code}`;
}
export function PersonalHrtfLibrary({currentHead,disabled,revision,onApply}:{currentHead:string;disabled:boolean;revision?:string;onApply:(id:string)=>Promise<void>}){
 const [entries,setEntries]=useState<Entry[]>([]),[busy,setBusy]=useState(false),[message,setMessage]=useState(""),[error,setError]=useState("");
 const [recommendation,setRecommendation]=useState<PersonalHrtfRecommendation|null>(null);
 const [picker,setPicker]=useState<{id?:string}|null>(null),[editing,setEditing]=useState<{id:string;copy:boolean;name:string}|null>(null);
 const [applying,setApplying]=useState<string|null>(null);
 const api=window.sdaDesktop;
 const refresh=async()=>{const values=await api?.listPersonalHrtf?.();if(values)setEntries(values);};
 useEffect(()=>{let alive=true;void api?.listPersonalHrtf?.().then(v=>{if(alive)setEntries(v)}).catch(e=>{if(alive)setError(String(e))});return()=>{alive=false};},[revision,currentHead,disabled]);
  useEffect(()=>{setRecommendation(null)},[currentHead,revision]);
 const run=async(work:()=>Promise<void>)=>{if(busy||disabled)return;setBusy(true);setError("");setMessage("");try{await work();await refresh()}catch(e){setError(String(e))}finally{setBusy(false)}};
 const imported=(paths:string[])=>void run(async()=>{if(paths.length!==1)throw Error("一次请选择一个个人档案");const result=await api?.importPersonalHrtf?.(paths[0]!);if(!result)throw Error("个人档案导入接口不可用");setMessage(`已导入“${result.name}”，点击切换即可使用。`)});
 const exported=(id:string,paths:string[])=>void run(async()=>{const result=await api?.personalHrtfArchive?.("export",id,paths[0]!);if(!result?.path)throw Error("导出接口不可用");setMessage(`已导出：${result.path}`)});
 const saveName=()=>{const value=editing;if(!value)return;void run(async()=>{if(value.copy){if(!api?.personalHrtfArchive)throw Error("另存接口不可用");await api.personalHrtfArchive("copy",value.id,value.name)}else{if(!api?.renamePersonalHrtf)throw Error("命名接口不可用");await api.renamePersonalHrtf(value.id,value.name)}setEditing(null);setMessage(value.copy?"已另存为独立档案。":"名称已保存。")})};
  const previewRecommendation=()=>{setRecommendation(null);void run(async()=>{if(!api?.recommendPersonalHrtf)throw Error("离线匹配接口不可用");const bundled=/^(?:ku100|h(?:[3-9]|1[0-9]|20))$/.test(currentHead);setRecommendation(await api.recommendPersonalHrtf(bundled?{previousHead:currentHead}:{}))})};
 const blocked=busy||disabled;
 return <section className="phrtf-library" aria-label="个人档案管理">
  <div className="phrtf-library-head"><h4>个人档案</h4><button disabled={blocked||!api?.importPersonalHrtf} onClick={()=>setPicker({})}>导入档案</button></div>
  <small>播放中可直接切换，无需暂停。支持导入 .phrtf / SOFA 档案。</small>
  <div className="phrtf-actions"><button disabled={blocked||!api?.recommendPersonalHrtf} onClick={previewRecommendation}>{recommendation?"重新评估离线匹配":"查看离线匹配建议"}</button></div>
  {recommendation&&<div className="phrtf-saved" role="status"><strong>离线建议 · {recommendation.selectedSubject.toUpperCase()} · {recommendationStatus(recommendation)}</strong><small>方法：{recommendationMethods[recommendation.method]??recommendation.method}；已使用 {recommendation.usedFeatures.length} 项测量特征。{recommendation.limitations.map(recommendationLimitation).join("；")}</small></div>}
  {!entries.length&&<p className="phrtf-library-empty">尚无个人档案，完成测试后会显示在这里。</p>}
  {entries.map(p=>{const legacyParametric=p.method==="parametric-feedback";return <article className={`phrtf-library-item${p.id===currentHead?" active":""}`} key={p.id}>
   <div><strong>{p.name}</strong>{p.id===currentHead&&<span className="phrtf-badge">使用中</span>}</div>
   <small>{p.directions} 个方向 · {p.method==="bundled-measured-proxy"?"内置实测代理":p.method==="parametric-feedback"?"旧版合成档案":"SOFA 测量"}</small>
   {legacyParametric&&<small className="phrtf-error">旧版随机合成档案不再用于播放，请选择内置实测 HRTF 或重新完成验证。</small>}
   <small className="phrtf-created">{p.createdAt&&Number.isFinite(Date.parse(p.createdAt))?<>{p.createdAtSource==='file'?'创建日期（文件记录）':'创建日期'} · <time dateTime={p.createdAt}>{new Date(p.createdAt).toLocaleString('zh-CN',{year:'numeric',month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit'})}</time></>:"创建日期未知"}</small>
   <div className="phrtf-actions">
    <button disabled={blocked||legacyParametric||p.id===currentHead} onClick={()=>void run(async()=>{setApplying(p.id);try{await onApply(p.id);setMessage(`已应用“${p.name}”，当前播放使用此档案。`)}finally{setApplying(null)}})}>{applying===p.id?"切换中…":legacyParametric?"需重新验证":p.id===currentHead?"已启用":"切换"}</button>
   </div>
   <details className="phrtf-file-actions"><summary>管理档案</summary><div className="phrtf-actions">
    <button disabled={blocked||!api?.renamePersonalHrtf} onClick={()=>setEditing({id:p.id,name:p.name,copy:false})}>命名</button>
    <button disabled={blocked||!api?.personalHrtfArchive} onClick={()=>setEditing({id:p.id,name:`${p.name} 副本`,copy:true})}>另存为</button>
    <button disabled={blocked||!api?.personalHrtfArchive} onClick={()=>setPicker({id:p.id})}>导出</button>
   </div></details>
  </article>})}
  {editing&&<form className="phrtf-library-name" onSubmit={e=>{e.preventDefault();saveName()}}><label>{editing.copy?"新档案名称":"档案名称"}<input autoFocus maxLength={80} aria-label="档案名称" disabled={blocked} value={editing.name} onChange={e=>setEditing({...editing,name:e.target.value})}/></label><div className="phrtf-actions"><button data-button="primary" disabled={blocked||!editing.name.trim()} type="submit">保存名称</button><button type="button" disabled={blocked} onClick={()=>setEditing(null)}>取消</button></div></form>}
  {message&&<p role="status" className="phrtf-library-message">{message}</p>}{error&&<p role="alert" className="phrtf-error">{error}</p>}
  {picker&&createPortal(<MediaPicker kind="hrtf" mode={picker.id?"folder":"files"} onClose={()=>setPicker(null)} onSelect={paths=>picker.id?exported(picker.id,paths):imported(paths)}/>,document.body)}
 </section>;
}
