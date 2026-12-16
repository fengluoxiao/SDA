import { useEffect, useState } from "react";
import { Alert } from "react-native";
import { headphoneEngine, parseHeadphone } from "./headphone-profiles";
export type HeadphoneDebugState = { enabled: boolean; port: number; fingerprint: string; code: string; addresses: string[]; connected: boolean; pending: null | { ticket: string; name: string }; detail: string };
export function useHeadphoneDebug() {
  const engine = headphoneEngine();
  const [state, setState] = useState<HeadphoneDebugState | null>(null), [busy, setBusy] = useState(false);
  const refresh = () => { try { setState(engine?.headphoneDebugState ? parseHeadphone(engine.headphoneDebugState()) : null); } catch { setState(null); } };
  useEffect(() => { refresh(); const timer = setInterval(refresh, 1000); return () => clearInterval(timer); }, [engine]);
  const run = async (action: () => unknown) => { if (busy) return; setBusy(true); try { await action(); refresh(); }
    catch (error) { Alert.alert("电脑耳机调试", error instanceof Error ? error.message : String(error)); } finally { setBusy(false); } };
  return { state, busy, configure: (enabled: boolean) => run(() => engine.configureHeadphoneDebug(enabled)),
    approve: (allowed: boolean) => run(() => engine.approveHeadphoneDebug(state?.pending?.ticket || "", allowed)),
    copy: () => run(() => engine.copyHeadphoneDebugConnection()) };
}
