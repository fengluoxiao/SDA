import { useState } from "react";
import { LAYOUTS } from "@sda/renderer";
import type { MonitorSettings, MonitorOutput } from "../vite-env";
import { HARDWARE_PRESETS, createHardwarePreset, matchingHardwarePreset } from "../hardware-presets";
import { speakerLabel } from "../speaker-labels";

export function blankMonitor(): MonitorSettings {
  return { enabled: false, levelDb: 0, dim: false, dimDb: -20, muted: false, bassEnabled: false, crossoverHz: 80, bassDb: 0, outputs: {},
    hardware: { enabled: false, inputDb: 0, dacBits: 24, lineRms: 2, gainDb: 26, railV: 28, currentA: 7, loadOhms: 8, outputOhms: .05, bandwidthHz: 60000 } };
}
const neutral = (): MonitorOutput => ({ trimDb: 0, delayMs: 0, invert: false, muted: false });

export default function MonitorProfileFields({ value, onChange }: { value: MonitorSettings; onChange(value: MonitorSettings): void }) {
  const [layout, setLayout] = useState("7.1.4");
  const hardware = { ...blankMonitor().hardware!, ...value.hardware };
  const channels = [...new Set([...(LAYOUTS[layout as keyof typeof LAYOUTS]?.map(s => s.name) || ["FrontLeft", "FrontRight"]), "LFE", ...Object.keys(value.outputs)])];
  const toggle = (key: "enabled" | "dim" | "muted" | "bassEnabled", label: string) => <label className="hp-check"><input type="checkbox" checked={value[key]} onChange={e => onChange({ ...value, [key]: e.target.checked })} />{label}</label>;
  const number = (key: "levelDb" | "dimDb" | "crossoverHz" | "bassDb", label: string, min: number, max: number) => <label>{label}<input type="number" min={min} max={max} step={.1} value={value[key]} onChange={e => { const n = e.target.valueAsNumber; if (Number.isFinite(n)) onChange({ ...value, [key]: n }); }} /></label>;
  const output = (name: string, patch: Partial<MonitorOutput>) => onChange({ ...value, outputs: { ...value.outputs, [name]: { ...neutral(), ...value.outputs[name], ...patch } } });
  return <fieldset>
    <legend>监听参数 · 由手机原生监听处理器执行</legend>
    <p className="dim">沿用电脑“监听”的电平、输出通道、低频管理和硬件链路。这里只编辑配置草稿；应用或发送预览后才改变声音。没有出现在当前歌曲布局里的通道不参与处理。</p>
    {toggle("enabled", "启用监听处理器")}
    <div className="hp-grid">{number("levelDb", "监听衰减 dB", -80, 0)}{number("dimDb", "DIM 衰减 dB", -40, 0)}{toggle("dim", "DIM")}{toggle("muted", "总静音")}</div>
    <details><summary>输出通道</summary>
      <label>显示布局<select value={layout} onChange={e => setLayout(e.target.value)}>{Object.keys(LAYOUTS).map(id => <option key={id} value={id}>{id}</option>)}</select></label>
      {channels.map(name => { const entry = value.outputs[name] || neutral(); return <fieldset key={name}><legend>{speakerLabel(name)}</legend><div className="hp-grid">
        {(["trimDb", "delayMs"] as const).map(key => <label key={key}>{key === "trimDb" ? "电平 dB" : "延时 ms"}<input type="number" min={key === "trimDb" ? -24 : 0} max={key === "trimDb" ? 6 : 20} step={.1} value={entry[key]} onChange={e => { const n = e.target.valueAsNumber; if (Number.isFinite(n)) output(name, { [key]: n }); }} /></label>)}
        {(["invert", "muted"] as const).map(key => <label key={key} className="hp-check"><input type="checkbox" checked={entry[key]} onChange={e => output(name, { [key]: e.target.checked })} />{key === "invert" ? "反相" : "静音"}</label>)}
      </div></fieldset>; })}
    </details>
    <details><summary>低频管理</summary>{toggle("bassEnabled", "启用低频管理")}<div className="hp-grid">{number("crossoverHz", "LR4 分频点 Hz", 40, 160)}{number("bassDb", "重定向低频电平 dB", -24, 6)}</div></details>
    <details><summary>硬件链路</summary>
      <p className="dim">沿用 SDA 的电路近似与 4× 过采样，未声称实测复刻功放。监听处理器开启时才启用链路。</p>
      <label className="hp-check"><input type="checkbox" checked={hardware.enabled} onChange={e => onChange({ ...value, hardware: { ...hardware, enabled: e.target.checked } })} />启用硬件链路</label>
      <label>功放参数配置<select value={matchingHardwarePreset(hardware)} onChange={e => { if (e.target.value) onChange(createHardwarePreset(e.target.value, { ...value, hardware })); }}><option value="">自定义参数</option>{HARDWARE_PRESETS.map(p => <option key={p.id} value={p.id}>{p.name}</option>)}</select></label>
      <div className="hp-grid">{([
        ["inputDb", "输入增益 dB", -60, 12, .5], ["dacBits", "DAC 位深 bit", 8, 24, 1], ["lineRms", "满幅线路输出 Vrms", .1, 12, .1],
        ["gainDb", "功放增益 dB", 0, 40, .5], ["railV", "峰值电压上限 V", 1, 80, .01], ["currentA", "峰值电流上限 A", .01, 30, .1],
        ["loadOhms", "负载阻抗 Ω", 2, 600, 1], ["outputOhms", "输出阻抗 Ω", 0, 20, .01], ["bandwidthHz", "标称带宽近似 Hz", 5000, 250000, 1000],
      ] as const).map(([key, label, min, max, step]) => <label key={key}>{label}<input type="number" min={min} max={max} step={step} value={hardware[key]} onChange={e => { const n = e.target.valueAsNumber; if (Number.isFinite(n)) onChange({ ...value, hardware: { ...hardware, [key]: key === "dacBits" ? Math.round(n) : n } }); }} /></label>)}</div>
    </details>
  </fieldset>;
}
