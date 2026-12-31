export interface ListeningProfile {
  rear: number;
  height: number;
  bassDb: number;
  trebleDb: number;
  diffuseFieldTuning: boolean;
  /** Direction-local HRTF diffuse-field processing; requires diffuseFieldTuning. */
  perSourceDiffuseField: boolean;
}
export const DEFAULT_LISTENING_PROFILE: Readonly<ListeningProfile> = Object.freeze({
  rear: 1,
  height: 1,
  bassDb: 0,
  trebleDb: 0,
  diffuseFieldTuning: false,
  perSourceDiffuseField: false,
});
export const DIFFUSE_FIELD_LABEL = "使用完全扩散场调音";
export const DIFFUSE_FIELD_DETAIL = "逐耳 HRTF 扩散场均衡（HDF/DTF）· 1/3 倍频程平滑与正则化 · 仅处理 HRTF，不分析歌曲、不创建缓存";
export const DIFFUSE_FIELD_DESCRIPTION = "已由发布方完成扩散场均衡的 SADIE II 资产不会重复处理；逐耳校正不等同耳机 HpTF 或 .sdaheadphone 设备补偿。";
export const PER_SOURCE_DIFFUSE_FIELD_LABEL = "逐声道／对象扩散场";
export const PER_SOURCE_DIFFUSE_FIELD_DETAIL = "逐方向估计局部扩散场并限制 ±3 dB · 声床声道按当前格式的固定扬声器布局处理（Dolby 7.1.4／360RA-13 等预设），对象按实时相对方向处理 · 仅处理 HRTF/BRIR 系数，不分析歌曲、不创建缓存";
export const PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION = "需先开启“使用完全扩散场调音”；关闭总开关会自动关闭。已由发布方完成扩散场均衡的资产不会重复处理。";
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
/** Parse a complete profile returned by native without re-deriving native policy. */
export function nativeListeningProfile(value: unknown): ListeningProfile | null {
  let v = value;
  try { if (typeof v === "string") v = JSON.parse(v); } catch { return null; }
  const s = v as Partial<ListeningProfile> | null;
  if (!s || ["rear", "height", "bassDb", "trebleDb"].some(key => {
    const k = key as "rear" | "height" | "bassDb" | "trebleDb"; const n = s[k];
    return typeof n !== "number" || !Number.isFinite(n) || (k === "rear" || k === "height" ? n < .5 || n > 1.5 : n < -3 || n > 3);
  }) || typeof s.diffuseFieldTuning !== "boolean" || typeof s.perSourceDiffuseField !== "boolean") return null;
  return {
    rear: s.rear!, height: s.height!, bassDb: s.bassDb!, trebleDb: s.trebleDb!,
    diffuseFieldTuning: s.diffuseFieldTuning,
    perSourceDiffuseField: s.perSourceDiffuseField,
  };
}
export function withDiffuseFieldTuning(value: unknown, enabled: boolean): ListeningProfile {
  const profile = listeningProfile(value);
  return {
    ...profile,
    diffuseFieldTuning: enabled,
    perSourceDiffuseField: enabled && profile.perSourceDiffuseField,
  };
}
export function withPerSourceDiffuseField(value: unknown, enabled: boolean): ListeningProfile {
  const profile = listeningProfile(value);
  return { ...profile, perSourceDiffuseField: profile.diffuseFieldTuning && enabled };
}
