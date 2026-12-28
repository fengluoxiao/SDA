import { useRef, useState } from "react";
type Profile = { rear: number; height: number; bassDb: number; trebleDb: number; diffuseFieldTuning: boolean; perSourceDiffuseField: boolean };
type NumericKey = "rear" | "height" | "bassDb" | "trebleDb";
const defaults: Profile = { rear: 1, height: 1, bassDb: 0, trebleDb: 0, diffuseFieldTuning: false, perSourceDiffuseField: false };
const perSourceLabel = "逐声源单独计算扩散场";
const perSourceDescription = "从当前 HRTF 的全部实测方向按球面权重计算扩散场平均（HDF）功率，再按每个声道和音频对象的实时方向应用四段高频对比；每个频带最多 ±2 dB，球面加权平均为零，保留左右耳到达时间差、声级差、原有相位和运动轨迹。需先开启“使用完全扩散场调音”，关闭总开关时会自动关闭；不读取耳机型号，不分析歌曲、不创建缓存，也不增加打开等待。";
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
  const [original,setOriginal] = useState(() => window.sdaDesktop?.getListeningProfile?.() ?? {...defaults});
  const [candidate,setCandidate]=useState(original), draft=useRef(original);
  const [comparing,setComparing]=useState(false),[error,setError]=useState("");
  const serial=useRef(0);
  if(!window.sdaDesktop?.setListeningProfile)return null;
  const apply=async(value:Profile,compare=false)=>{
    const profile={...value,perSourceDiffuseField:value.diffuseFieldTuning&&value.perSourceDiffuseField};
    const token=++serial.current;
    try {
      if(!await window.sdaDesktop!.setListeningProfile!(profile))throw Error("试听设置未被接受");
      if(token===serial.current){setComparing(compare);setError("");}
    }catch(e){if(token===serial.current)setError(String(e));}
  };
  const setDiffuseFieldTuning=(enabled:boolean)=>{
    const next={...draft.current,diffuseFieldTuning:enabled,perSourceDiffuseField:enabled&&draft.current.perSourceDiffuseField};
    draft.current=next;setCandidate(next);
    setOriginal(current=>({...current,diffuseFieldTuning:enabled,perSourceDiffuseField:enabled&&current.perSourceDiffuseField}));
    void apply(next);
  };
  const setPerSourceDiffuseField=(enabled:boolean)=>{
    const next={...draft.current,perSourceDiffuseField:draft.current.diffuseFieldTuning&&enabled};
    draft.current=next;setCandidate(next);
    setOriginal(current=>({...current,perSourceDiffuseField:current.diffuseFieldTuning&&enabled}));
    void apply(next);
  };
  const resetCalibration=()=>{
    const next={...defaults,diffuseFieldTuning:draft.current.diffuseFieldTuning,perSourceDiffuseField:draft.current.diffuseFieldTuning&&draft.current.perSourceDiffuseField};
    draft.current=next;setCandidate(next);void apply(next);
  };
  return <>
  <fieldset className="settings-group" disabled={diffuseFieldDisabled}>
    <legend>通用调音</legend>
    <label className="settings-switch" title="完整拟合 HE 1 官方手册第 54 页的 22 个扩散场参考点，应用指向理想扩散场零偏差线的固定反向修正，不复刻 HE 1 音色。不读取耳机型号或 .sdaheadphone，也不等同逐耳机校准。不设固定前级衰减，不分析歌曲或创建缓存。">
      <span>使用完全扩散场调音 <small>完整 HE 1 参考曲线 · 通用预设</small></span>
      <input type="checkbox" role="switch" checked={candidate.diffuseFieldTuning}
        onChange={e=>setDiffuseFieldTuning(e.target.checked)} />
    </label>
    <p className="dim">依据 HE 1 官方手册第 54 页的完整 22 点扩散场参考偏差，反向修正到理想扩散场的零偏差参考线，不复刻 HE 1 的剩余音色，也不替代对当前耳机的个体测量；它会对任意耳机或扬声器的 SDA 输出使用同一组修正，并叠加在现有输出配置之后。文件混音参数和硬件监听旁路时不生效。</p>
    <label className="settings-switch" style={{opacity:candidate.diffuseFieldTuning?1:.55}} title={perSourceDescription}>
      <span>{perSourceLabel} <small>声道 + objects 方向相关频带对比 · 每频带最多 ±2 dB · 不改 ITD/ILD 与运动时序</small></span>
      <input type="checkbox" role="switch" checked={candidate.perSourceDiffuseField}
        disabled={!candidate.diffuseFieldTuning}
        onChange={e=>setPerSourceDiffuseField(e.target.checked)} />
    </label>
    <p className="dim">{perSourceDescription}</p>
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
