import type { ObservableState } from "@expo/ui";
import React, { useCallback, useEffect, useRef } from "react";
import { scheduleOnRN, scheduleOnUI } from "react-native-worklets";
import { swiftUI } from "./IOSSystemTabs";
import type {
  NativeSettingsToggleProps,
  NativeSettingsToggleResult,
} from "./NativeSettingsToggle";

// The desired mirror is written before the rendered state so SwiftUI's native
// onChange callback can distinguish a JS mirror from a user gesture.
function mirrorNativeToggle(
  state: ObservableState<boolean>,
  desired: ObservableState<boolean>,
  value: boolean,
) {
  "worklet";
  if (desired.value !== value) desired.value = value;
  if (state.value !== value) state.value = value;
}

function isPromiseLike(value: NativeSettingsToggleResult): value is Promise<boolean | void> {
  return !!value && typeof (value as Promise<boolean | void>).then === "function";
}

export function NativeSyncSettingsToggle({
  isOn,
  onIsOnChange,
  disabled = false,
  ...toggleProps
}: NativeSettingsToggleProps) {
  const { SyncToggle, useNativeState } = swiftUI!;
  const state = useNativeState(isOn);
  const desired = useNativeState(isOn);
  const canonicalRef = useRef(isOn);
  const handlerRef = useRef(onIsOnChange);
  const disabledRef = useRef(disabled);
  const mountedRef = useRef(false);
  const revisionRef = useRef(0);
  const userIntentRef = useRef<boolean | null>(null);

  canonicalRef.current = isOn;
  handlerRef.current = onIsOnChange;
  disabledRef.current = disabled;

  const restoreCanonical = useCallback((revision: number) => {
    if (!mountedRef.current || revision !== revisionRef.current) return;
    userIntentRef.current = null;
    scheduleOnUI(mirrorNativeToggle, state, desired, canonicalRef.current);
  }, [desired, state]);

  const notifyNativeChange = useCallback((next: boolean) => {
    if (!mountedRef.current) return;
    const revision = ++revisionRef.current;
    if (disabledRef.current) {
      restoreCanonical(revision);
      return;
    }

    userIntentRef.current = next;
    let result: NativeSettingsToggleResult;
    try {
      result = handlerRef.current(next);
    } catch {
      restoreCanonical(revision);
      return;
    }

    if (isPromiseLike(result)) {
      result.then(accepted => {
        if (!mountedRef.current || revision !== revisionRef.current) return;
        if (accepted === false) {
          restoreCanonical(revision);
          return;
        }
        userIntentRef.current = null;
      }, () => {
        if (!mountedRef.current || revision !== revisionRef.current) return;
        restoreCanonical(revision);
      });
      return;
    }
    if (result === false) restoreCanonical(revision);
    else userIntentRef.current = null;
  }, [restoreCanonical]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      revisionRef.current += 1;
    };
  }, []);

  useEffect(() => {
    const pendingIntent = userIntentRef.current;
    if (pendingIntent !== null && pendingIntent !== isOn) {
      revisionRef.current += 1;
      userIntentRef.current = null;
    }
    if (pendingIntent === isOn) userIntentRef.current = null;
    scheduleOnUI(mirrorNativeToggle, state, desired, isOn);
  }, [desired, isOn, state]);

  const handleNativeChange = useCallback((next: boolean) => {
    "worklet";
    if (next === desired.value) return;
    desired.value = next;
    scheduleOnRN(notifyNativeChange, next);
  }, [desired, notifyNativeChange]);

  return <SyncToggle
    {...toggleProps}
    isOn={state}
    onIsOnChangeSync={handleNativeChange}
  />;
}
