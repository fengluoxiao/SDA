import React, { useEffect, useState } from "react";
import { Alert } from "react-native";
import { swiftUI } from "./IOSSystemTabs";

type OutputDevice = {
  name: string; uid: string; bluetoothA2dp: boolean; profile: string;
};
const reference = "reference";
const xm5 = "sony-wh1000xm5-broad-v1";
function parse(value: unknown): OutputDevice | null {
  try {
    const data = typeof value === "string" ? JSON.parse(value) : value;
    if (!data || typeof data.name !== "string" || typeof data.uid !== "string") return null;
    return { name: data.name, uid: data.uid, bluetoothA2dp: data.bluetoothA2dp === true,
      profile: data.profile === xm5 ? xm5 : reference };
  } catch { return null; }
}

export function IOSOutputDeviceSettings() {
  const engine = (globalThis as any).expo?.modules?.SdaEngine;
  const [device, setDevice] = useState<OutputDevice | null>(null);
  useEffect(() => {
    // Mirror the native route snapshot only. Native notifications own discovery,
    // device binding and DSP; this UI interval never scans or selects hardware.
    const refresh = () => {
      try { setDevice(parse(engine?.outputDeviceSettings?.())); } catch { setDevice(null); }
    };
    refresh();
    const timer = setInterval(refresh, 1000);
    return () => clearInterval(timer);
  }, [engine]);
  if (!swiftUI) return null;
  const { Section, Text, Picker } = swiftUI;
  const { tag, pickerStyle, disabled, font } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  const save = (profile: string) => {
    if (!device?.uid || ![reference, xm5].includes(profile)) return;
    try {
      if (!engine?.bindOutputDeviceProfile) throw new Error("请更新原生模块");
      setDevice(parse(engine.bindOutputDeviceProfile(device.uid, profile)));
    } catch (error) { Alert.alert("耳机配置", error instanceof Error ? error.message : String(error)); }
  };
  return <Section title="当前输出设备" footer={<Text>显示当前音频输出，不代表已佩戴。首次确认耳机配置后按设备 ID 记住，之后连接自动使用。专用配置使用 SDA 空间渲染；后端切换在下次播放生效。</Text>}>
    <Text>{device?.name || "等待原生音频模块"}</Text>
    <Text modifiers={[font({ textStyle: "caption" })]}>{device?.uid ? `设备 ID：${device.uid}` : "设备 ID：暂无"}</Text>
    <Picker label="此设备的声音配置" selection={device?.profile || reference} onSelectionChange={save}
      modifiers={[pickerStyle("menu"), disabled(!device?.uid || !device.bluetoothA2dp)]}>
      <Text modifiers={[tag(reference)]}>原始输出</Text>
      <Text modifiers={[tag(xm5)]}>Sony WH-1000XM5</Text>
    </Picker>
  </Section>;
}
