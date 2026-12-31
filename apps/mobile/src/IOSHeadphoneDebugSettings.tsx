import React from "react";
import { swiftUI } from "./IOSSystemTabs";
import { useHeadphoneDebug } from "./headphone-debug";
import { NativeSettingsToggle } from "./NativeSettingsToggle";
export function IOSHeadphoneDebugSettings() {
  const p = useHeadphoneDebug(); if (!swiftUI) return null;
  const { Section, Text, Button } = swiftUI;
  const { disabled, font } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  return <Section title="电脑调试耳机配置" footer={<Text>电脑按此手机 IP 连接。复制连接信息，在电脑耳机适配页粘贴，再在这里允许连接。电脑编辑，手机参数只读并使用当前耳机试听；未写入的预览在断线、换耳机或进入后台时恢复正式配置。</Text>}>
    <NativeSettingsToggle label="允许电脑调试" isOn={p.state?.enabled || false} onIsOnChange={p.configure} disabled={p.busy || !p.state} modifiers={[disabled(p.busy || !p.state)]} />
    {p.state?.enabled && <>
      {(p.state.addresses || []).map(host => <Text key={host} modifiers={[font({ textStyle: "caption" })]}>{host}:{p.state!.port}</Text>)}
      <Text>配对码：{p.state.code}</Text>
      <Text modifiers={[font({ textStyle: "caption" })]}>SHA-256：{p.state.fingerprint}</Text>
      <Button label="复制连接信息" systemImage="doc.on.doc" onPress={() => { void p.copy(); }} modifiers={[disabled(p.busy)]} />
      {!!p.state.pending && <>
        <Text>{p.state.pending.name} 请求连接</Text>
        <Button label="允许此电脑调试" onPress={() => { void p.approve(true); }} modifiers={[disabled(p.busy)]} />
        <Button label="拒绝" role="destructive" onPress={() => { void p.approve(false); }} modifiers={[disabled(p.busy)]} />
      </>}
      <Text>{p.state.connected ? "已连接 · 手机参数只读" : "等待电脑连接"}</Text>
    </>}
  </Section>;
}
