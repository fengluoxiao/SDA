import type { ToggleProps } from "@expo/ui/swift-ui";
import React from "react";
import { swiftUI } from "./IOSSystemTabs";

export type NativeSettingsToggleResult = boolean | void | Promise<boolean | void>;

export type NativeSettingsToggleProps = Omit<ToggleProps, "isOn" | "onIsOnChange" | "children"> & {
  isOn: boolean;
  onIsOnChange(value: boolean): NativeSettingsToggleResult;
  /** JS-side guard for taps delivered before SwiftUI's disabled update commits. */
  disabled?: boolean;
};

const hasNativeSyncToggleView = (() => {
  if (!swiftUI?.SyncToggle || !swiftUI?.useNativeState) return false;
  try {
    return !!(globalThis as any).expo?.getViewConfig?.("ExpoUI", "SyncToggleView");
  } catch {
    return false;
  }
})();

let nativeSyncSettingsToggle:
  | React.ComponentType<NativeSettingsToggleProps>
  | null
  | undefined;

function nativeSyncToggleComponent(): React.ComponentType<NativeSettingsToggleProps> | null {
  if (!hasNativeSyncToggleView) return null;
  if (nativeSyncSettingsToggle !== undefined) return nativeSyncSettingsToggle;
  try {
    // Loading worklets is deferred until the installed native binary advertises
    // SyncToggleView. Older binaries retain the controlled Toggle fallback.
    nativeSyncSettingsToggle = (
      require("./NativeSettingsToggleSync") as typeof import("./NativeSettingsToggleSync")
    ).NativeSyncSettingsToggle;
  } catch {
    nativeSyncSettingsToggle = null;
  }
  return nativeSyncSettingsToggle;
}

export function NativeSettingsToggle(props: NativeSettingsToggleProps) {
  if (!swiftUI?.Toggle) return null;
  const NativeSyncToggle = nativeSyncToggleComponent();
  if (!NativeSyncToggle) {
    const { disabled: _disabled, onIsOnChange, ...toggleProps } = props;
    const modifiers = props.disabled
      ? [
          ...(toggleProps.modifiers ?? []),
          (require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers"))
            .disabled(true),
        ]
      : toggleProps.modifiers;
    return <swiftUI.Toggle
      {...toggleProps}
      modifiers={modifiers}
      onIsOnChange={next => { void onIsOnChange(next); }}
    />;
  }
  return <NativeSyncToggle {...props} />;
}
