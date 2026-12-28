export interface ListeningProfile { rear: number; height: number; bassDb: number; trebleDb: number; diffuseFieldTuning: boolean }
export const DEFAULT_LISTENING_PROFILE: Readonly<ListeningProfile> = Object.freeze({ rear: 1, height: 1, bassDb: 0, trebleDb: 0, diffuseFieldTuning: false });
export const DIFFUSE_FIELD_LABEL = "使用完全扩散场调音";
export const DIFFUSE_FIELD_DETAIL = "通用固定调音 · 不绑定耳机或 .sdaheadphone";
export const DIFFUSE_FIELD_DESCRIPTION = "参考 HE 1 官方手册的扩散场参考偏差，应用指向理想扩散场零偏差线的固定反向修正，不复刻 HE 1 音色。对任意耳机或扬声器的 SDA 输出使用同一组修正，并叠加在现有耳机补偿之后；不读取耳机型号或 .sdaheadphone，也不等同逐耳机校准。不设固定衰减，不分析歌曲或创建缓存。";
export function listeningProfile(value: unknown): ListeningProfile {
  let v = value;
  try { if (typeof v === "string") v = JSON.parse(v); } catch { return { ...DEFAULT_LISTENING_PROFILE }; }
  const s = v as Partial<ListeningProfile> | null;
  if (!s || ["rear", "height", "bassDb", "trebleDb"].some(key => {
    const k = key as "rear" | "height" | "bassDb" | "trebleDb"; const n = s[k];
    return typeof n !== "number" || !Number.isFinite(n) || (k === "rear" || k === "height" ? n < .5 || n > 1.5 : n < -3 || n > 3);
  }) || (s.diffuseFieldTuning !== undefined && typeof s.diffuseFieldTuning !== "boolean")) return { ...DEFAULT_LISTENING_PROFILE };
  return { rear: s.rear!, height: s.height!, bassDb: s.bassDb!, trebleDb: s.trebleDb!, diffuseFieldTuning: s.diffuseFieldTuning === true };
}
export function withDiffuseFieldTuning(value: unknown, enabled: boolean): ListeningProfile {
  return { ...listeningProfile(value), diffuseFieldTuning: enabled };
}
