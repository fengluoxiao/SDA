import MonitorProfileFields, {blankMonitor} from "./MonitorProfileFields";
import type {MonitorSettings} from "../vite-env";
import { useEffect, useRef, useState } from "react";
import SheetHeading from "./SheetHeading";
import "./HeadphoneProfileEditor.css";

type Band = { kind: "peaking" | "low-shelf" | "high-shelf"; frequencyHz: number; q: number; gainDb: number };
type Source = { id: string; kind: string; title: string; url?: string; revision?: string; sha256?: string; notes?: string };
type License = { sourceIds: string[]; license: string; attribution: string; text: string; url?: string };
type HptfEar = { bands: Band[]; gainDb: number; delaySamples: number; inverted: boolean; firCoefficients?: number[] };
export type HeadphoneDocument = {
  profileId: string; meta: { schema: string; name: string; manufacturer: string; model: string; author: string; creationKind: string; scope: string;
    rendererSampleRate: number; stereoMode: string; conditions: Record<string, string>; description: string };
  preampDb: number | null; bands: Band[]; monitor?:MonitorSettings|null;
  hptf?: { left: HptfEar; right: HptfEar } | null;
  sources: { schema: string; entries: Source[] }; licenses: { schema: string; entries: License[] };
};
type Curve = [number, number][];
type Inspection = { document: HeadphoneDocument; summary: { id: string; preampDb: number; maximumResponseDb: number; hptf?: HeadphoneDocument["hptf"] };
  response: Curve; responseLeft?: Curve; responseRight?: Curve };
type Snapshot = { route: { name: string; uid: string }; routeRevision: number; baseline: string; acceptedSequence: number; preparedSequence: number; activeSequence: number; nativeBackend: boolean; error?: string };
const MAX_FIR_TAPS = 1024, MAX_FIR_COEFFICIENT = 64;
function blankHptfEar(): HptfEar { return { bands: [], gainDb: 0, delaySamples: 0, inverted: false }; }
function parseFirCoefficients(text: string): { coefficients?: number[]; error: string } {
  const tokens = text.trim().split(/[\s,;]+/).filter(Boolean);
  if (!tokens.length) return { error: "" };
  if (tokens.length > MAX_FIR_TAPS) return { error: `FIR 最多 ${MAX_FIR_TAPS} 个抽头，当前为 ${tokens.length}` };
  const coefficients = tokens.map(Number);
  if (coefficients.some(value => !Number.isFinite(value))) return { error: "FIR 系数必须全部是有限数值" };
  if (coefficients.some(value => Math.abs(value) > MAX_FIR_COEFFICIENT)) return { error: `每个 FIR 系数必须在 ±${MAX_FIR_COEFFICIENT} 内` };
  if (coefficients.every(value => value === 0)) return { error: "FIR 不能全部为零" };
  return { coefficients, error: "" };
}
function curvePath(curve: Curve): string {
  return curve.map(([f, db], i) => `${i ? "L" : "M"}${30 + Math.log10(f / 20) / 3 * 560},${Math.max(0, Math.min(180, 20 - db * 6))}`).join(" ");
}
function HptfEarFields({ side, ear, onChange, onError }: { side: "left" | "right"; ear: HptfEar; onChange(ear: HptfEar): void; onError(error: string): void }) {
  const [firText, setFirText] = useState(() => ear.firCoefficients?.join(" ") ?? "");
  const [firError, setFirError] = useState("");
  const emitted = useRef(ear.firCoefficients), report = useRef(onError);
  report.current = onError;
  useEffect(() => {
    if (emitted.current === ear.firCoefficients) return;
    emitted.current = ear.firCoefficients; setFirText(ear.firCoefficients?.join(" ") ?? ""); setFirError(""); report.current("");
  }, [ear.firCoefficients]);
  const label = side === "left" ? "左耳" : "右耳";
  const setBand = (index: number, band: Band) => onChange({ ...ear, bands: ear.bands.map((old, i) => i === index ? band : old) });
  const setFir = (text: string) => {
    setFirText(text); const parsed = parseFirCoefficients(text);
    if (parsed.error) { setFirError(parsed.error); report.current(parsed.error); return; }
    setFirError(""); report.current(""); const next = { ...ear };
    if (parsed.coefficients) next.firCoefficients = parsed.coefficients; else delete next.firCoefficients;
    emitted.current = next.firCoefficients; onChange(next);
  };
  return <fieldset><legend>{label} HPTF</legend><div className="hp-grid">
    <label>附加增益 dB<input type="number" min={-24} max={12} step={0.1} value={ear.gainDb} onChange={e => onChange({ ...ear, gainDb: Number(e.target.value) })} /></label>
    <label>整数延迟（48 kHz 样本）<input type="number" min={0} max={480} step={1} value={ear.delaySamples} onChange={e => onChange({ ...ear, delaySamples: Number(e.target.value) })} /></label>
    <label className="hp-check"><input type="checkbox" checked={ear.inverted} onChange={e => onChange({ ...ear, inverted: e.target.checked })} />反相</label></div>
    <div className="hp-actions"><button disabled={ear.bands.length >= 32} onClick={() => onChange({ ...ear, bands: [...ear.bands, { kind: "peaking", frequencyHz: 1000, q: 0.7, gainDb: 0 }] })}>添加{label}频段</button></div>
    <div className="hp-band-table"><div>类型</div><div>频率 Hz</div><div>Q</div><div>增益 dB</div><div />
      {ear.bands.map((band, i) => <div className="hp-band-row" key={i}><select aria-label={`${label}频段 ${i + 1} 类型`} value={band.kind} onChange={e => setBand(i, { ...band, kind: e.target.value as Band["kind"] })}>
        <option value="peaking">Peaking</option><option value="low-shelf">Low shelf</option><option value="high-shelf">High shelf</option></select>
        <input aria-label={`${label}频段 ${i + 1} 频率`} type="number" min={20} max={20000} value={band.frequencyHz} onChange={e => setBand(i, { ...band, frequencyHz: Number(e.target.value) })} />
        <input aria-label={`${label}频段 ${i + 1} Q`} type="number" min={0.1} max={10} step={0.01} value={Number(band.q.toPrecision(6))} onChange={e => setBand(i, { ...band, q: Number(e.target.value) })} />
        <input aria-label={`${label}频段 ${i + 1} 增益`} type="number" min={-18} max={12} step={0.1} value={Number(band.gainDb.toPrecision(6))} onChange={e => setBand(i, { ...band, gainDb: Number(e.target.value) })} />
        <button aria-label={`删除${label}频段 ${i + 1}`} onClick={() => onChange({ ...ear, bands: ear.bands.filter((_, n) => n !== i) })}>删除</button></div>)}</div>
    <label>可选 FIR 系数（因果卷积，逗号或空白分隔）<textarea rows={3} value={firText} onChange={e => setFir(e.target.value)} placeholder="例如：0 0.25 0.75 0" /></label>
    <p className={firError ? "hp-error" : "dim"}>{firError || `${ear.firCoefficients?.length ?? 0} / ${MAX_FIR_TAPS} 抽头；空值使用 v1.2，含系数时写入 v1.3。系数可表达任意相位与小数样本延迟。`}</p>
  </fieldset>;
}
function empty(profileId: string): HeadphoneDocument {
  return { profileId, meta: { schema: "sdaheadphone.meta/1", name: "我的耳机配置", manufacturer: "", model: "", author: "Personal profile", creationKind: "manual", scope: "model",
    rendererSampleRate: 48000, stereoMode: "shared-coefficients", conditions: { anc: "unspecified", vendorEq: "off", padsOrTips: "stock", connection: "unspecified", firmware: "unspecified" }, description: "用户制作的固定均衡配置，未经耳机测量。" },
    preampDb: null, bands: [], sources: { schema: "sdaheadphone.sources/1", entries: [{ id: "author", kind: "manual", title: "User-authored equalizer" }] },
    licenses: { schema: "sdaheadphone.licenses/1", entries: [{ sourceIds: ["author"], license: "CC0-1.0", attribution: "Personal profile", text: "The author dedicates this original configuration to the public domain under CC0 1.0. No third-party measurement data is included.", url: "https://creativecommons.org/publicdomain/zero/1.0/" }] } };
}
export default function HeadphoneProfileEditor({ onClose, importPath,initialMonitor,onBack }: { onClose(): void; importPath?: string | null;initialMonitor?:MonitorSettings;onBack?:()=>void }) {
  const api = window.sdaDesktop?.headphoneEditor;
  const [document, setDocument] = useState<HeadphoneDocument | null>(null);
  const [inspection, setInspection] = useState<Inspection | null>(null), [dirty, setDirty] = useState(true);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState(""), [error, setError] = useState("");
  const [remote, setRemote] = useState<"off" | "pairing" | "connected">("off"), [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [address, setAddress] = useState(""), [fingerprint, setFingerprint] = useState(""), [code, setCode] = useState("");
  const [firErrors, setFirErrors] = useState({ left: "", right: "" });
  const firInvalid = !!(firErrors.left || firErrors.right);
  const [documentEpoch, setDocumentEpoch] = useState(0);
  const [live, setLive] = useState(false); const revision = useRef(0), running = useRef(false), lastPreview = useRef(-1);
  const update = (next: HeadphoneDocument) => { revision.current++; setDocument(next); setDirty(true); };
  useEffect(() => { if (!api) return; let alive = true; void api(importPath ? { op: "openPath", path: importPath } : { op: "new" }).then(result => { if (alive) { revision.current++; setFirErrors({ left: "", right: "" }); setDocumentEpoch(old => old + 1); if (result.document) { setDocument(result.document); setInspection(result); setDirty(false); } else setDocument({...empty(result.profileId),...(initialMonitor?{monitor:structuredClone(initialMonitor)}:{})}); } }).catch(e => setError(String(e)));
    return () => { alive = false; }; }, [api, importPath]);
  useEffect(() => () => { void api?.({ op: "disconnect" }).catch(() => {}); }, [api]);
  const run = async (op: string, extra: Record<string, unknown> = {}) => {
    if (["validate", "save", "apply", "preview", "commit"].includes(op) && firInvalid) { setError("请先修正 HPTF FIR 系数"); return; }
    if (!api || running.current) return; running.current = true; setBusy(true); setError(""); const at = revision.current; if (op === "preview") lastPreview.current = at;
    try {
      const result = await api({ op, document, ...extra });
      if (result?.document && op === "import") { setFirErrors({ left: "", right: "" }); setDocumentEpoch(old => old + 1); update(result.document); setInspection(result); setDirty(false); }
      else if (result?.summary && at === revision.current) { setInspection(result); setDirty(false); }
      if (op === "pasteConnection") { setAddress(result.endpoint); setFingerprint(result.fingerprint); setCode(result.code); setMessage("已填入手机连接信息"); }
      else if (op === "connect") { setRemote("pairing"); setMessage("请在手机上允许这台电脑调试"); }
      else if (op === "disconnect") { setRemote("off"); setLive(false); setSnapshot(null); setMessage("已断开，手机恢复正式配置"); }
      else if (op === "new") { setFirErrors({ left: "", right: "" }); setDocumentEpoch(old => old + 1); update(empty(result.profileId)); setInspection(null); setMessage("已新建配置"); }
      else if (result) setMessage(op === "commit" ? "已写入手机；正式绑定由手机确认的当前输出决定" : op === "preview" ? "已送达手机，实际生效以原生状态为准" : op === "apply" ? "电脑原生已接受配置" : op === "save" ? "已导出 .sdaheadphone" : op === "bypass" ? "电脑耳机适配已停用" : "原生校验通过");
    } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { running.current = false; setBusy(false); }
  };
  useEffect(() => {
    if (!api || remote === "off") return; let alive = true, polling = false;
    const poll = async () => { if (polling) return; polling = true;
      try { const result = await api({ op: remote === "pairing" ? "pollPair" : "snapshot" });
        if (alive && result.connected) { setRemote("connected"); setSnapshot(result.snapshot); }
      } catch (e) { if (alive) { setError(String(e)); setRemote("off"); setLive(false); void api({ op: "disconnect" }).catch(() => {}); } }
      finally { polling = false; }
    };
    void poll(); const timer = setInterval(() => { void poll(); }, 1000);
    return () => { alive = false; clearInterval(timer); };
  }, [api, remote]);
  useEffect(() => { if (!live || remote !== "connected" || !document || busy || firInvalid || lastPreview.current === revision.current) return;
    const timer = setTimeout(() => { void run("preview"); }, 300); return () => clearTimeout(timer);
  }, [document, live, remote, busy, firInvalid]);
  if (!api) return null;
  const field = (label: string, value: string, change: (value: string) => void) => <label><span>{label}</span><input value={value} onChange={e => change(e.target.value)} /></label>;
  const setMeta = (key: "name" | "manufacturer" | "model" | "author" | "description", value: string) => document && update({ ...document, meta: { ...document.meta, [key]: value } });
  const setBand = (index: number, band: Band) => document && update({ ...document, bands: document.bands.map((old, i) => i === index ? band : old) });
  const setSource = (index:number,key:keyof Source,value:string) => {
    if (!document) return;
    const previous=document.sources.entries[index];if (!previous) return;
    const source:Source={...previous,[key]:value};
    if ((key==="url" || key==="revision" || key==="sha256" || key==="notes") && !value) delete source[key];
    update({...document,sources:{...document.sources,entries:document.sources.entries.map((old,i)=>i===index?source:old)}});
  };
  return <div className="panel float-panel desktop-sheet headphone-profile-editor">
    <SheetHeading title="sdaheadphone 耳机适配" detail="电脑编辑 · 手机只读导入 · IP 真机调试" onClose={onClose} />
    <div className="hp-actions">{onBack&&<button onClick={onBack}>返回监听</button>}<button disabled={busy} onClick={() => { void run("new"); }}>新建</button><button disabled={busy} onClick={() => { void run("import"); }}>导入配置</button>
      <button disabled={busy || !document || firInvalid} onClick={() => { void run("validate"); }}>验证并查看曲线</button><button disabled={busy || !document || firInvalid} onClick={() => { void run("save"); }}>导出 .sdaheadphone</button></div>
    {document && <>
      <div className="hp-grid">{field("配置名称", document.meta.name, v => setMeta("name", v))}{field("作者", document.meta.author, v => setMeta("author", v))}
        {field("品牌", document.meta.manufacturer, v => setMeta("manufacturer", v))}{field("型号", document.meta.model, v => setMeta("model", v))}</div>
      <p className="dim">配置与设备 ID/MAC 无关。导入手机后，为手机当前输出重新绑定即可；不用为每台设备重新制作。</p>
      <div className="hp-grid"><label>制作依据<select value={document.meta.creationKind} onChange={e => update({ ...document, meta: { ...document.meta, creationKind: e.target.value } })}>
        <option value="manual">个人手动调整（未经测量）</option><option value="published-eq">公开参数 EQ</option><option value="measurement-derived">有来源的测量</option></select></label>
        <label>适用范围<select value={document.meta.scope} onChange={e => update({ ...document, meta: { ...document.meta, scope: e.target.value } })}><option value="model">型号</option><option value="individual">个人</option></select></label>
        {Object.entries(document.meta.conditions).map(([key, value]) => <div key={key}>{field(key, value, v => update({ ...document, meta: { ...document.meta, conditions: { ...document.meta.conditions, [key]: v } } }))}</div>)}</div>
      {field("适用说明", document.meta.description, v => setMeta("description", v))}
      <h3>监听处理器</h3>
      <div className="hp-actions"><label className="hp-check"><input type="checkbox" checked={!!document.monitor} onChange={e=>update({...document,monitor:e.target.checked?blankMonitor():null})}/>在文件中包含监听参数</label>
        <button disabled={busy} onClick={()=>{void window.sdaDesktop?.getCinemaSettings?.().then(state=>update({...document,monitor:structuredClone(state.settings.monitor??blankMonitor())})).catch(e=>setError(String(e)));}}>读取当前监听参数</button></div>
      {document.monitor&&<MonitorProfileFields value={document.monitor} onChange={monitor=>update({...document,monitor})}/>}
      <h3>固定均衡</h3><p className="dim">两耳相同系数、独立历史。固定前级由滤波器响应确定，不分析歌曲、不动态补偿音量。</p>
      <div className="hp-actions"><label className="hp-check"><input type="checkbox" checked={document.preampDb === null} onChange={e => update({ ...document, preampDb: e.target.checked ? null : inspection?.summary.preampDb ?? 0 })} />自动计算固定余量</label>
        {document.preampDb !== null && <label>前级 dB<input type="number" min={-30} max={0} step={0.1} value={document.preampDb} onChange={e => update({ ...document, preampDb: Number(e.target.value) })} /></label>}
        <button disabled={document.bands.length >= 32} onClick={() => update({ ...document, bands: [...document.bands, { kind: "peaking", frequencyHz: 1000, q: 0.7, gainDb: 0 }] })}>添加频段</button></div>
      <div className="hp-band-table"><div>类型</div><div>频率 Hz</div><div>Q</div><div>增益 dB</div><div />
        {document.bands.map((band, i) => <div className="hp-band-row" key={i}><select aria-label={`频段 ${i + 1} 类型`} value={band.kind} onChange={e => setBand(i, { ...band, kind: e.target.value as Band["kind"] })}>
          <option value="peaking">Peaking</option><option value="low-shelf">Low shelf</option><option value="high-shelf">High shelf</option></select>
          <input aria-label={`频段 ${i + 1} 频率`} type="number" min={20} max={20000} value={band.frequencyHz} onChange={e => setBand(i, { ...band, frequencyHz: Number(e.target.value) })} />
          <input aria-label={`频段 ${i + 1} Q`} type="number" min={0.1} max={10} step={0.01} value={Number(band.q.toPrecision(6))} onChange={e => setBand(i, { ...band, q: Number(e.target.value) })} />
          <input aria-label={`频段 ${i + 1} 增益`} type="number" min={-18} max={12} step={0.1} value={Number(band.gainDb.toPrecision(6))} onChange={e => setBand(i, { ...band, gainDb: Number(e.target.value) })} />
          <button aria-label={`删除频段 ${i + 1}`} onClick={() => update({ ...document, bands: document.bands.filter((_, n) => n !== i) })}>删除</button></div>)}</div>
      <h3>逐耳 HpTF / FIR 硬件补偿</h3><p className="dim">左右耳独立处理，位于共享固定均衡之后。RBJ 频段用于最小相位幅频修正；可选 FIR 直接按因果卷积执行，可表达任意相位、分数样本延迟与较长脉冲。手机端保持只读。</p>
      <div className="hp-actions"><label className="hp-check"><input type="checkbox" checked={!!document.hptf} onChange={e => { setFirErrors({ left: "", right: "" }); update({ ...document, hptf: e.target.checked ? { left: blankHptfEar(), right: blankHptfEar() } : null }); }} />包含逐耳 HPTF</label></div>
      {document.hptf && <div className="hp-grid">
        <HptfEarFields key={`${documentEpoch}-left`} side="left" ear={document.hptf.left} onChange={ear => update({ ...document, hptf: { ...document.hptf!, left: ear } })} onError={error => setFirErrors(old => old.left === error ? old : { ...old, left: error })} />
        <HptfEarFields key={`${documentEpoch}-right`} side="right" ear={document.hptf.right} onChange={ear => update({ ...document, hptf: { ...document.hptf!, right: ear } })} onError={error => setFirErrors(old => old.right === error ? old : { ...old, right: error })} />
      </div>}
      {inspection && <div className="hp-curve"><svg role="img" aria-label="原生验证的耳机补偿频响" viewBox="0 0 600 190">
        {[0, -6, -12, -18, -24].map(db => <g key={db}><line x1="30" x2="590" y1={20 - db * 6} y2={20 - db * 6} stroke="currentColor" opacity=".15" /><text x="0" y={24 - db * 6} fill="currentColor" fontSize="10">{db}</text></g>)}
        {inspection.responseLeft && inspection.responseRight ? <>
          <path d={curvePath(inspection.responseLeft)} stroke="#81a7ff" fill="none" strokeWidth="2" /><path d={curvePath(inspection.responseRight)} stroke="#f2a65a" fill="none" strokeWidth="2" />
          <text x="480" y="14" fill="#81a7ff" fontSize="10">左耳</text><text x="520" y="14" fill="#f2a65a" fontSize="10">右耳</text>
        </> : <path d={curvePath(inspection.response)} stroke="#81a7ff" fill="none" strokeWidth="2" />}
        <text x="30" y="186" fill="currentColor" fontSize="10">20 Hz</text><text x="550" y="186" fill="currentColor" fontSize="10">20 kHz</text></svg>
        <p className="dim">{dirty ? "上次通过验证的响应，当前修改尚未验证。" : "当前配置已通过原生验证。"} 固定前级 {inspection.summary.preampDb.toFixed(2)} dB，扫描最大增益 {inspection.summary.maximumResponseDb.toFixed(3)} dB。</p></div>}
      <details><summary>来源与发布许可（随二进制一起保存）</summary>
        {document.sources.entries.map((source, i) => <fieldset key={i}><legend>来源 {i + 1}</legend><div className="hp-grid">
          {(["id", "kind", "title", "url", "revision", "sha256", "notes"] as const).map(key => <div key={key}>{field(key, source[key] || "", v => setSource(i,key,v))}</div>)}</div>
          <button onClick={() => update({ ...document, sources: { ...document.sources, entries: document.sources.entries.filter((_, n) => n !== i) } })}>删除来源</button></fieldset>)}
        <button disabled={document.sources.entries.length >= 16} onClick={() => update({ ...document, sources: { ...document.sources, entries: [...document.sources.entries, { id: `source-${document.sources.entries.length + 1}`, kind: "published-eq", title: "" }] } })}>添加来源</button>
        {document.licenses.entries.map((license, i) => { const change = (patch: Partial<License>) => update({ ...document, licenses: { ...document.licenses, entries: document.licenses.entries.map((old, n) => n === i ? { ...old, ...patch } : old) } });
          return <fieldset key={i}><legend>许可 {i + 1}</legend><div className="hp-grid">{field("来源 ID（逗号分隔）", license.sourceIds.join(","), v => change({ sourceIds: v.split(",").map(s => s.trim()).filter(Boolean) }))}
            {field("许可标识", license.license, v => change({ license: v }))}{field("署名", license.attribution, v => change({ attribution: v }))}{field("许可链接", license.url || "", v => change({ url: v }))}</div>
            <label>许可正文<textarea rows={5} value={license.text} onChange={e => change({ text: e.target.value })} /></label>
            <button onClick={() => update({ ...document, licenses: { ...document.licenses, entries: document.licenses.entries.filter((_, n) => n !== i) } })}>删除许可</button></fieldset>; })}
        <button disabled={document.licenses.entries.length >= 16} onClick={() => update({ ...document, licenses: { ...document.licenses, entries: [...document.licenses.entries, { sourceIds: [], license: "", attribution: "", text: "" }] } })}>添加许可</button>
      </details>
      <div className="hp-actions"><button disabled={busy || firInvalid} onClick={() => { void run("apply"); }}>在电脑本机试听</button><button disabled={busy} onClick={() => { void run("bypass"); }}>停用电脑适配</button></div>
    </>}
    <h3>按 IP 连接手机调试</h3><p className="dim">手机开启“允许电脑调试”，填写手机显示的地址、证书指纹和配对码，再在手机允许连接。试听由手机原生输出，手机参数保持只读。</p>
    <div className="hp-grid">{field("手机 IP:端口", address, setAddress)}{field("8 位配对码", code, setCode)}</div>{field("手机证书 SHA-256 指纹", fingerprint, setFingerprint)}
    <div className="hp-actions"><button disabled={busy || remote !== "off"} onClick={() => { void run("pasteConnection"); }}>粘贴手机连接信息</button><button disabled={busy || remote !== "off"} onClick={() => { void run("connect", { endpoint: address, fingerprint, code }); }}>连接手机</button>
      <button disabled={remote === "off"} onClick={() => { void run("disconnect"); }}>断开并恢复正式配置</button></div>
    {remote === "pairing" && <p role="status">等待手机允许连接…</p>}
    {remote === "connected" && <>
      <p>{snapshot?.route.name || "手机输出"} · {snapshot?.nativeBackend ? "原生后端" : "需要下次播放使用原生后端"}</p>
      <p className="dim">手机接受序号 {snapshot?.acceptedSequence ?? 0} · 准备完成 {snapshot?.preparedSequence ?? 0} · 原生生效 {snapshot?.activeSequence ?? 0}</p>
      <label className="hp-check"><input type="checkbox" checked={live} onChange={e => setLive(e.target.checked)} />编辑后自动在手机临时预览</label>
      <div className="hp-actions"><button disabled={busy || !document || firInvalid} onClick={() => { void run("preview"); }}>手机临时预览</button><button disabled={busy} onClick={() => { void run("compare", { selection: "baseline" }); }}>A：正式配置</button>
        <button disabled={busy} onClick={() => { void run("compare", { selection: "preview" }); }}>B：临时配置</button><button disabled={busy || !document || firInvalid} onClick={() => { void run("commit"); }}>写入手机并绑定当前输出</button></div>
      <p className="dim">未写入的修改只在本次调试中预览；断开或换耳机后恢复正式配置。配置不包含手机设备 ID 或 MAC。</p>
    </>}
    <p role={error ? "alert" : "status"} className={error ? "hp-error" : "dim"}>{error || message}</p>
  </div>;
}
