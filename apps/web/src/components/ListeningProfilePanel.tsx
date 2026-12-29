import { useRef, useState } from "react";
type Profile = { rear: number; height: number; bassDb: number; trebleDb: number; diffuseFieldTuning: boolean; perSourceDiffuseField: boolean };
type NumericKey = "rear" | "height" | "bassDb" | "trebleDb";
const defaults: Profile = { rear: 1, height: 1, bassDb: 0, trebleDb: 0, diffuseFieldTuning: false, perSourceDiffuseField: false };
const diffuseFieldDetail = "逐耳 HRTF 扩散场均衡（HDF/DTF）· 1/3 倍频程平滑与正则化 · 仅处理 HRTF，不分析歌曲、不创建缓存";
const diffuseFieldDescription = "已由发布方完成扩散场均衡的 SADIE II 资产不会重复处理；逐耳校正不等同耳机 HpTF 或 .sdaheadphone 设备补偿。";
const perSourceLabel = "逐声道／对象扩散场";
const perSourceDetail = "逐方向估计局部扩散场并限制 ±3 dB · 声床声道按当前格式的固定扬声器布局处理（Dolby 7.1.4／360RA-13 等预设），对象按实时相对方向处理 · 仅处理 HRTF/BRIR 系数，不分析歌曲、不创建缓存";
const perSourceDescription = "需先开启“使用完全扩散场调音”；关闭总开关会自动关闭。已由发布方完成扩散场均衡的资产不会重复处理。";
const normalize = (value: Partial<Profile> | undefined): Profile => {
  const diffuseFieldTuning = value?.diffuseFieldTuning === true;
  return {
    ...defaults,
    ...value,
    diffuseFieldTuning,
    perSourceDiffuseField: diffuseFieldTuning && value?.perSourceDiffuseField === true,
  };
};
const rows: {key:NumericKey;label:string;min:number;max:number;step:number;description:string}[] = [
  {key:"rear",label:"后方辨识",min:.5,max:1.5,step:.1,description:"只调整原有细节，保留声源位置"},
  {key:"height",label:"上下辨识",min:.5,max:1.5,step:.1,description:"头顶和底部方向连续变化"},
  {key:"bassDb",label:"耳机低频",min:-3,max:3,step:.5,description:"宽频段低架调整，dB"},
  {key:"trebleDb",label:"耳机高频",min:-3,max:3,step:.5,description:"宽频段高架调整，dB"},
];
export function ListeningProfilePanel({ calibrationDisabled = false, diffuseFieldDisabled = false }: {
  calibrationDisabled?: boolean;
  diffuseFieldDisabled?: boolean;
}) {
  const [original,setOriginal] = useState(() => normalize(window.sdaDesktop?.getListeningProfile?.() ?? defaults));
  const [candidate,setCandidate]=useState(original), draft=useRef(original);
  const [comparing,setComparing]=useState(false),[error,setError]=useState("");
  const serial=useRef(0);
  if(!window.sdaDesktop?.setListeningProfile)return null;
  const apply=async(value:Profile,compare=false)=>{
    const profile=normalize(value);
    const token=++serial.current;
    try {
      if(!await window.sdaDesktop!.setListeningProfile!(profile))throw Error("试听设置未被接受");
      if(token===serial.current){setComparing(compare);setError("");}
    }catch(e){if(token===serial.current)setError(String(e));}
  };
  const setDiffuseFieldTuning=(enabled:boolean)=>{
    const next=normalize({...draft.current,diffuseFieldTuning:enabled});
    draft.current=next;setCandidate(next);
    setOriginal(current=>normalize({...current,diffuseFieldTuning:enabled}));
    void apply(next);
  };
  const setPerSourceDiffuseField=(enabled:boolean)=>{
    const next=normalize({...draft.current,perSourceDiffuseField:enabled});
    draft.current=next;setCandidate(next);
    setOriginal(current=>normalize({...current,perSourceDiffuseField:enabled}));
    void apply(next);
  };
  const resetCalibration=()=>{
    const next=normalize({...defaults,diffuseFieldTuning:draft.current.diffuseFieldTuning,perSourceDiffuseField:draft.current.perSourceDiffuseField});
    draft.current=next;setCandidate(next);void apply(next);
  };
  return <>
  <fieldset className="settings-group" disabled={diffuseFieldDisabled}>
    <legend>通用调音</legend>
    <label className="settings-switch" title={`${diffuseFieldDetail}。${diffuseFieldDescription}`}>
      <span>使用完全扩散场调音 <small>逐耳 HDF/DTF · 1/3 倍频程 · 无歌曲分析或缓存</small></span>
      <input type="checkbox" role="switch" checked={candidate.diffuseFieldTuning}
        onChange={e=>setDiffuseFieldTuning(e.target.checked)} />
    </label>
    <p className="dim">{diffuseFieldDetail}。{diffuseFieldDescription}</p>
    <label className="settings-switch" style={{opacity:candidate.diffuseFieldTuning?1:.55}} title={`${perSourceDetail}。${perSourceDescription}`}>
      <span>{perSourceLabel} <small>固定声床方向 + 实时对象方向 · 仅处理 HRTF/BRIR · 无歌曲分析或缓存</small></span>
      <input type="checkbox" role="switch" checked={candidate.perSourceDiffuseField}
        disabled={!candidate.diffuseFieldTuning}
        onChange={e=>setPerSourceDiffuseField(e.target.checked)} />
    </label>
    <p className="dim">{perSourceDetail}。{perSourceDescription}</p>
  </fieldset>
  <fieldset className="settings-group" disabled={calibrationDisabled}>
    <legend>耳机与个人试听校准</legend>
    <p className="dim">戴好常用耳机，播放熟悉且包含后方、上下声源的片段，再逐项试听。这些是听感偏好，不是个人 HRTF 或耳机频响测量；主音量与峰值保护仍然生效。</p>
    {rows.map(row=><label key={row.key} className="settings-row" style={{display:"block",marginBottom:14}}>
      <span>{row.label} · {candidate[row.key].toFixed(1)}{row.key.endsWith("Db")?" dB":""}</span>
      <input style={{width:"100%"}} aria-label={row.label} type="range" min={row.min} max={row.max} step={row.step} value={candidate[row.key]}
        onChange={e=>{const next={...draft.current,[row.key]:Number(e.target.value)};draft.current=next;setCandidate(next);void apply(next);}} />
      <small className="dim">{row.description}</small>
    </label>)}
    <div style={{display:"flex",gap:8,flexWrap:"wrap"}}>
      <button onClick={()=>void apply(comparing?draft.current:original,!comparing)}>{comparing?"听本次选择":"听进入前设置"}</button>
      <button onClick={()=>void apply(draft.current)}>保存本次选择</button>
      <button onClick={resetCalibration}>恢复默认</button>
      <button onClick={()=>{draft.current=original;setCandidate(original);void apply(original);}}>取消并恢复</button>
    </div>
    <p role="status">{error || (comparing?"正在听进入前的设置":"正在听本次选择；调整会自动保存")}</p>
  </fieldset>
  </>;
}
