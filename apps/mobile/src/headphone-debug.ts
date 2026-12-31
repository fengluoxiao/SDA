import { useEffect, useRef, useState } from "react";
import { Alert } from "react-native";
import { headphoneEngine, parseHeadphone } from "./headphone-profiles";
export type HeadphoneDebugState = { enabled: boolean; port: number; fingerprint: string; code: string; addresses: string[]; connected: boolean; pending: null | { ticket: string; name: string }; detail: string };
export function useHeadphoneDebug() {
  const engine = headphoneEngine();
  const [state, setState] = useState<HeadphoneDebugState | null>(null), [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const configureDesiredRef = useRef<boolean | null>(null);
  const configureWorkerRef = useRef<Promise<boolean> | null>(null);
  const refresh = () => { try { setState(engine?.headphoneDebugState ? parseHeadphone(engine.headphoneDebugState()) : null); } catch { setState(null); } };
  useEffect(() => { refresh(); const timer = setInterval(refresh, 1000); return () => clearInterval(timer); }, [engine]);
  const run = async (action: () => unknown) => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(true);
    try {
      await action();
      refresh();
      return true;
    } catch (error) {
      Alert.alert("电脑耳机调试", error instanceof Error ? error.message : String(error));
      return false;
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };
  const configure = (enabled: boolean) => {
    configureDesiredRef.current = enabled;
    if (configureWorkerRef.current) return configureWorkerRef.current;
    if (busyRef.current) {
      configureDesiredRef.current = null;
      return false;
    }
    busyRef.current = true;
    setBusy(true);
    const worker = (async () => {
      let accepted = false;
      try {
        while (configureDesiredRef.current !== null) {
          const next = configureDesiredRef.current;
          configureDesiredRef.current = null;
          try {
            await engine.configureHeadphoneDebug(next);
            refresh();
            accepted = true;
          } catch (error) {
            accepted = false;
            Alert.alert("电脑耳机调试", error instanceof Error ? error.message : String(error));
          }
        }
        return accepted;
      } finally {
        configureWorkerRef.current = null;
        busyRef.current = false;
        setBusy(false);
      }
    })();
    configureWorkerRef.current = worker;
    return worker;
  };
  return { state, busy, configure,
    approve: (allowed: boolean) => run(() => engine.approveHeadphoneDebug(state?.pending?.ticket || "", allowed)),
    copy: () => run(() => engine.copyHeadphoneDebugConnection()) };
}
