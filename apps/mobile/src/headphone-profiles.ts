import { useEffect, useState } from "react";
import { Alert, Share, Platform } from "react-native";
import * as DocumentPicker from "expo-document-picker";

export type HeadphoneHptfEar = {
  bands: { kind: string; frequencyHz: number; q: number; gainDb: number }[];
  gainDb: number; delaySamples: number; inverted: boolean; firCoefficients?: number[];
};
export type HeadphoneHptf = { left: HeadphoneHptfEar; right: HeadphoneHptfEar };
export type HeadphoneState = {
  route: { name: string; uid: string; transport: string; singleOutput: boolean };
  profiles: { id: string; name: string; model: string; builtin: boolean }[];
  selected: null | { id: string; profileId: string; name: string; preampDb: number; bands: { kind: string; frequencyHz: number; q: number; gainDb: number }[];
    meta: { description: string; conditions: Record<string, string>; author: string }; sources: unknown; licenses: unknown;monitor?:unknown;hptf?:HeadphoneHptf|null };
  baseline: string; pendingUntilNextPlayback: boolean; loading: boolean; loadErrors: number; nativeBackend: boolean; parametersReadOnly: boolean;
  acceptedRevision: number; activeRevision: number; rejectedRevision: number; bypassed: boolean; error: string;
};
export function headphoneEngine(): any { return (globalThis as any).expo?.modules?.SdaEngine; }
export function parseHeadphone<T>(value: unknown): T {
  return (typeof value === "string" ? JSON.parse(value) : value) as T;
}
export function isHeadphoneFile(name: string): boolean { return /\.sdaheadphone(?:[?#].*)?$/i.test(name); }
export async function importHeadphoneAsset(asset: { uri: string; name: string; size?: number }): Promise<{ name: string }> {
  if (!isHeadphoneFile(asset.name)) throw new Error("请选择 .sdaheadphone 文件");
  if (asset.size !== undefined && asset.size > 262144) throw new Error("耳机配置不能超过 256 KiB");
  const engine = headphoneEngine();
  if (!engine?.importHeadphoneProfile) throw new Error("请安装支持 sdaheadphone 的原生版本");
  return parseHeadphone(await engine.importHeadphoneProfile(asset.uri));
}
export async function openHeadphoneLink(uri: string): Promise<boolean> {
  let name = uri; try { name = decodeURIComponent(uri); } catch {}
  if (!isHeadphoneFile(name)) return false;
  try { const profile = await importHeadphoneAsset({ uri, name }); Alert.alert("耳机配置已导入", `${profile.name}\n请在设置的当前输出设备中选择并绑定。`); }
  catch (error) { Alert.alert("耳机配置导入失败", error instanceof Error ? error.message : String(error)); }
  return true;
}
export function useHeadphoneProfiles() {
  const engine = headphoneEngine();
  const [state, setState] = useState<HeadphoneState | null>(null);
  const [busy, setBusy] = useState(false);
  const refresh = () => {
    try { setState(engine?.headphoneProfileState ? parseHeadphone(engine.headphoneProfileState()) : null); } catch { setState(null); }
  };
  useEffect(() => { refresh(); const timer = setInterval(refresh, 1000); return () => clearInterval(timer); }, [engine]);
  const perform = async (action: () => Promise<void> | void) => {
    if (busy) return; setBusy(true);
    try { await action(); refresh(); } catch (error) { Alert.alert("耳机配置", error instanceof Error ? error.message : String(error)); }
    finally { setBusy(false); }
  };
  const bind = (id: string) => perform(async () => {
    if (!state?.route.uid || !state.route.singleOutput) throw new Error("当前输出没有可绑定的设备 ID");
    await engine.bindOutputDeviceProfile(state.route.uid, id);
  });
  const importFile = () => perform(async () => {
    const result = await DocumentPicker.getDocumentAsync({ type: "*/*", copyToCacheDirectory: true, multiple: false });
    if (result.canceled) return;
    const profile = await importHeadphoneAsset(result.assets[0]!);
    Alert.alert("已导入", `${profile.name}\n请选择当前输出设备使用的配置。`);
  });
  const exportFile = () => perform(async () => {
    if (!state?.selected) return;
    const file = parseHeadphone<{ uri: string }>(await engine.exportHeadphoneProfile(state.selected.id));
    if (Platform.OS !== "android") await Share.share({ url: file.uri, title: state.selected.name });
  });
  const remove = () => {
    if (!state?.selected || state.profiles.find(p => p.id === state.selected!.id)?.builtin) return;
    Alert.alert("删除耳机配置", "解除此配置的设备绑定并删除导入文件。", [{ text: "取消", style: "cancel" },
      { text: "删除", style: "destructive", onPress: () => { void perform(async () => { await engine.deleteHeadphoneProfile(state.selected!.id); }); } }]);
  };
  const status = !state ? "等待原生耳机配置模块" : state.error ? state.error : state.loadErrors ? `${state.loadErrors} 份配置未能加载，请重新导入` : state.bypassed ? "当前文件调优路径已旁路耳机配置" :
    !state.selected ? "原始输出" : !state.nativeBackend || state.pendingUntilNextPlayback ? "已绑定 · 下次播放应用" :
      state.rejectedRevision === state.acceptedRevision ? "原生未接受本次配置" :
        state.activeRevision === state.acceptedRevision ? "原生已生效" : "已接受 · 等待原生生效";
  return { state, busy, refresh, bind, importFile, exportFile, remove, status };
}
