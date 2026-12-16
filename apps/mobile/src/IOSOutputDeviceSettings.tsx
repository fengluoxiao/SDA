import React from "react";
import { IOSHeadphoneDebugSettings } from "./IOSHeadphoneDebugSettings";
import { Alert } from "react-native";
import { swiftUI } from "./IOSSystemTabs";
import { useHeadphoneProfiles } from "./headphone-profiles";

export function IOSOutputDeviceSettings() {
  const p = useHeadphoneProfiles();
  if (!swiftUI) return null;
  const { Section, Text, Picker, Button } = swiftUI;
  const { tag, pickerStyle, disabled, font } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  const device = p.state?.route, selected = p.state?.selected;
  return <>
    <Section title="当前输出设备" footer={<Text>先导入配置，再为当前输出设备绑定。名称只用于显示；设备 ID 变化后重新绑定，配置无需重做。有线插口或 USB 标识可能属于适配器，换耳机后请确认配置。这里显示输出设备，不表示已佩戴。</Text>}>
      <Text>{device?.name || "等待原生音频模块"}</Text>
      <Text modifiers={[font({ textStyle: "caption" })]}>{device?.uid ? `设备 ID：${device.uid}` : "设备 ID：暂无"}</Text>
      <Picker label="此设备的声音配置" selection={p.state?.baseline || "reference"} onSelectionChange={id => { void p.bind(String(id)); }}
        modifiers={[pickerStyle("menu"), disabled(p.busy || !device?.uid || !device.singleOutput)]}>
        <Text modifiers={[tag("reference")]}>原始输出</Text>
        {(p.state?.profiles || []).map(profile => <Text key={profile.id} modifiers={[tag(profile.id)]}>{profile.name} · {profile.id.slice(0, 8)}</Text>)}
      </Picker>
      <Text modifiers={[font({ textStyle: "caption" })]}>{p.status}</Text>
    </Section>
    <Section title="耳机适配文件" footer={<Text>支持导入 .sdaheadphone。手机参数只读，电脑负责编辑。导入不分析歌曲；打开歌曲不检测耳机或读取配置文件。需要切换原生后端时在下次播放生效。</Text>}>
      <Button label={p.busy ? "正在处理…" : "导入 .sdaheadphone"} systemImage="square.and.arrow.down" onPress={() => { void p.importFile(); }} modifiers={[disabled(p.busy || !p.state)]} />
      {!!selected && <>
        <Text>{selected.name}</Text>
        <Text modifiers={[font({ textStyle: "caption" })]}>作者：{selected.meta.author} · 配置版本：{selected.id.slice(0, 12)}</Text>
        <Text modifiers={[font({ textStyle: "caption" })]}>固定前级 {selected.preampDb.toFixed(2)} dB · {selected.bands.length} 个频段 · 参数只读</Text>
        {selected.bands.map((band, i) => <Text key={i} modifiers={[font({ textStyle: "caption" })]}>{`${band.kind} · ${band.frequencyHz.toFixed(0)} Hz · Q ${band.q.toFixed(2)} · ${band.gainDb.toFixed(2)} dB`}</Text>)}
        <Text modifiers={[font({ textStyle: "caption" })]}>{Object.entries(selected.meta.conditions).map(([key, value]) => `${key}: ${value}`).join("\n")}</Text>
        {!!selected.monitor&&<Button label="监听参数（只读）" systemImage="slider.horizontal.3" onPress={()=>Alert.alert("监听参数（原生执行）",JSON.stringify(selected.monitor,null,2))}/>}
        <Button label="来源与许可" systemImage="info.circle" onPress={() => Alert.alert(selected.name, JSON.stringify({ profileId: selected.profileId, fileSha256: selected.id, sources: selected.sources, licenses: selected.licenses }, null, 2))} />
        <Button label="分享配置原文件" systemImage="square.and.arrow.up" onPress={() => { void p.exportFile(); }} modifiers={[disabled(p.busy)]} />
        {!p.state?.profiles.find(profile => profile.id === selected.id)?.builtin && <Button label="删除此配置" role="destructive" onPress={p.remove} modifiers={[disabled(p.busy)]} />}
      </>}
    </Section>
    <IOSHeadphoneDebugSettings />
  </>;
}
