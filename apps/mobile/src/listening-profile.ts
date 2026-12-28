export interface ListeningProfile { rear: number; height: number; bassDb: number; trebleDb: number; diffuseFieldTuning: boolean; perSourceDiffuseField: boolean }
export const DEFAULT_LISTENING_PROFILE: Readonly<ListeningProfile> = Object.freeze({ rear: 1, height: 1, bassDb: 0, trebleDb: 0, diffuseFieldTuning: false, perSourceDiffuseField: false });
export const DIFFUSE_FIELD_LABEL = "使用完全扩散场调音";
export const DIFFUSE_FIELD_DETAIL = "完整 HE 1 参考曲线 · 通用预设";
export const DIFFUSE_FIELD_DESCRIPTION = "完整拟合 HE 1 官方手册第 54 页的 22 个扩散场参考点，应用指向理想扩散场零偏差线的固定反向修正，不复刻 HE 1 音色。对任意耳机或扬声器的 SDA 输出使用同一组修正，并叠加在现有耳机补偿之后；不读取耳机型号或 .sdaheadphone，也不等同逐耳机校准。不设固定前级衰减，不分析歌曲、不创建缓存，也不增加打开等待。";
export const PER_SOURCE_DIFFUSE_FIELD_LABEL = "逐声源单独计算扩散场";
export const PER_SOURCE_DIFFUSE_FIELD_DETAIL = "声道 + objects 方向相关频带对比 · 每频带最多 ±2 dB · 不改 ITD/ILD 与运动时序";
export const PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION = "从当前 HRTF 的全部实测方向按球面权重计算扩散场平均（HDF）功率，再按每个声道和音频对象的实时方向应用四段高频对比；每个频带最多 ±2 dB，球面加权平均为零，保留左右耳到达时间差、声级差、原有相位和运动轨迹。需先开启“使用完全扩散场调音”，关闭总开关时会自动关闭；不读取耳机型号，不分析歌曲、不创建缓存，也不增加打开等待。";
export function listeningProfile(value: unknown): ListeningProfile {
  let v = value;
  try { if (typeof v === "string") v = JSON.parse(v); } catch { return { ...DEFAULT_LISTENING_PROFILE }; }
  const s = v as Partial<ListeningProfile> | null;
  if (!s || ["rear", "height", "bassDb", "trebleDb"].some(key => {
    const k = key as "rear" | "height" | "bassDb" | "trebleDb"; const n = s[k];
    return typeof n !== "number" || !Number.isFinite(n) || (k === "rear" || k === "height" ? n < .5 || n > 1.5 : n < -3 || n > 3);
  }) || (s.diffuseFieldTuning !== undefined && typeof s.diffuseFieldTuning !== "boolean")
    || (s.perSourceDiffuseField !== undefined && typeof s.perSourceDiffuseField !== "boolean")) return { ...DEFAULT_LISTENING_PROFILE };
  const diffuseFieldTuning = s.diffuseFieldTuning === true;
  return {
    rear: s.rear!, height: s.height!, bassDb: s.bassDb!, trebleDb: s.trebleDb!,
    diffuseFieldTuning,
    perSourceDiffuseField: diffuseFieldTuning && s.perSourceDiffuseField === true,
  };
}
export function withDiffuseFieldTuning(value: unknown, enabled: boolean): ListeningProfile {
  const profile = listeningProfile(value);
  return { ...profile, diffuseFieldTuning: enabled, perSourceDiffuseField: enabled && profile.perSourceDiffuseField };
}
export function withPerSourceDiffuseField(value: unknown, enabled: boolean): ListeningProfile {
  const profile = listeningProfile(value);
  return { ...profile, perSourceDiffuseField: profile.diffuseFieldTuning && enabled };
}
