import { showPersonalHrtfSettings } from "./personal-hrtf";
import { IOSOutputDeviceSettings } from "./IOSOutputDeviceSettings";
import { showListeningCalibration } from "./listening-calibration";
import { sceneDisplayCapabilities } from "./scene-display";
import { supportsIOSGlass } from "./ios-platform-version";
import { spatialHeadIndicator } from "./spatial-head-indicator";
import { IOSNativePage, hasNativePageHeader } from "./IOSNativePage";
import { useNavigationPreferences } from "./navigation-preferences";
import { supportsEmbeddedMotionArtwork } from "./motion-artwork-capability";
import { CHARACTER_THEMES, useAppTheme, validTheme } from "./app-theme";
import React, { useState, useEffect } from "react";
import { Alert, Modal, Platform, PlatformColor, StyleSheet, View, useWindowDimensions } from "react-native";
import { swiftUI } from "./IOSSystemTabs";
import type { PlayerProps } from "./RemotePlayer";
import { JOC_SPARSE_LABEL, JOC_SPARSE_DESCRIPTION } from "./joc-settings";
import renderingPresets from "../rendering-presets.json";
import sharedRenderProfile from "../ios-experiments/active.json";
import { isPresetSelected } from "./ios-ui-model";
import { DIFFUSE_FIELD_DESCRIPTION, DIFFUSE_FIELD_DETAIL, DIFFUSE_FIELD_LABEL, PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION, PER_SOURCE_DIFFUSE_FIELD_DETAIL, PER_SOURCE_DIFFUSE_FIELD_LABEL, withDiffuseFieldTuning, withPerSourceDiffuseField } from "./listening-profile";
import { IOS_SETTINGS_TABS, type IOSSettingsTabId } from "./settings-tabs";
import { NativeSettingsToggle } from "./NativeSettingsToggle";

const hasView = (name: string) => !!(globalThis as any).expo?.getViewConfig?.("ExpoUI", name);
export const hasNativeIOSSettings = !!swiftUI && ["HostView", "FormView", "SectionView", "ToggleView", "PickerView", "TextView", "Button", "HStackView", "VStackView", "TabView", "Tab"].every(hasView);

// Use the same UIKit settings stack in Expo Go and the standalone app.
// The transition stack hides its own bar; native pages own their headers.
const hasUIKitSettingsNavigation = hasNativePageHeader;
const nativeScreens: typeof import("react-native-screens") | null =
  hasUIKitSettingsNavigation ? require("react-native-screens") : null;

export const hasIOSControllerStatusBar = !!swiftUI && hasNativeIOSSettings && !!nativeScreens;

// Settings uses one inline system title. Never add a second large title
// inside the hosted Form; keep the same header in Expo Go and the app.

const settingsButtonStyle = supportsIOSGlass(Platform.OS, Platform.Version) ? "glass" : "bordered";

const playerActionIconSize = 22;

export function IOSSettingsButton({ onPress, sideDock = false }: { onPress(): void; sideDock?: boolean }) {
  return IOSGlassIconButton({ onPress, symbol: "gearshape", label: "更多设置" });
}

export const hasIOSGlassIconButton = !!swiftUI && hasView("Button");
export function IOSGlassIconButton({ onPress, symbol, label, iconSize = playerActionIconSize, selected, value, disabled: isDisabled = false }: {
  onPress(): void; symbol: "gearshape" | "arrow.down.right.and.arrow.up.left" | "arrow.up.left.and.arrow.down.right" | "text.bubble" | "translate" | "character.bubble";
  label: string; iconSize?: number; selected?: boolean; value?: string; disabled?: boolean;
}) {
  if (!swiftUI || !hasView("Button")) return null;
  const { Host, Button } = swiftUI;
  const { accessibilityLabel, accessibilityValue, labelStyle, buttonStyle, buttonBorderShape, disabled, font, frame } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  const image = hasView("ImageView") ? <swiftUI.Image systemName={symbol} size={iconSize}
    color={selected === undefined ? undefined : selected ? "#ffffff" : "rgba(255,255,255,.5)"}
    modifiers={iconSize === playerActionIconSize ? [] : [frame({ width: playerActionIconSize, height: playerActionIconSize })]} /> : undefined;
  return <Host ignoreSafeArea="container" alignment="center" style={{ width: 44, height: 44 }}>
    <Button label={image ? undefined : label} systemImage={image ? undefined : symbol} onPress={() => { if (!isDisabled) onPress(); }}
      modifiers={[labelStyle("iconOnly"), ...(!image ? [font({ size: iconSize })] : []), buttonStyle(settingsButtonStyle), buttonBorderShape("circle"), accessibilityLabel(label),
        ...(value ? [accessibilityValue(value)] : []), ...(isDisabled ? [disabled(true)] : [])]}>{image}</Button>
  </Host>;
}

function IOSSettingsBackButton({ onPress }: { onPress(): void }) {
  if (!swiftUI) return null;
  const { Host, Button } = swiftUI;
  const { labelStyle, buttonStyle, buttonBorderShape, accessibilityLabel, controlSize, font, frame } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  return <Host ignoreSafeArea="container" alignment="center" style={{ width: 44, height: 44 }}>
    <Button label="返回" systemImage="chevron.left" onPress={onPress} modifiers={[
      labelStyle("iconOnly"), controlSize("large"), font({ size: 22, weight: "semibold" }),
      buttonStyle(settingsButtonStyle), buttonBorderShape("circle"), frame({ width: 44, height: 44 }), accessibilityLabel("返回播放器"),
    ]} />
  </Host>;
}

export function IOSHeadTrackingButton({ enabled, disabled: isDisabled, accent, activeIconColor = accent, onSelect, onDisable, spatialEnabled = true, sideDock = false, headYaw = 0, inactiveColor = "#ffffff" }: {
  enabled: boolean; spatialEnabled?: boolean; onDisable?(): void; disabled: boolean; accent: string; activeIconColor?: string; onSelect(enabled: boolean): void; sideDock?: boolean; headYaw?: number; inactiveColor?: string;
}) {
  if (!swiftUI || !hasView("Button")) return null;
  const { Host, Menu, Picker, Text } = swiftUI;
  const { accessibilityLabel, labelStyle, buttonStyle, buttonBorderShape, disabled, tint, foregroundColor, tag, pickerStyle, rotation3DEffect, font } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  const indicator = spatialHeadIndicator(spatialEnabled, enabled, headYaw, activeIconColor, inactiveColor);
  const label = indicator.label;
  const image = hasView("ImageView") ? <swiftUI.Image systemName={indicator.symbol} size={playerActionIconSize}
    modifiers={[rotation3DEffect({ angle: indicator.poseDegrees, axis: { y: 1 }, perspective: .35 }), foregroundColor(indicator.color)]} /> : null;
  const modifiers = [labelStyle("iconOnly"), ...(!image ? [font({ size: playerActionIconSize })] : []), buttonStyle(settingsButtonStyle), buttonBorderShape("circle"),
    accessibilityLabel(label), disabled(isDisabled), tint(indicator.active ? accent : inactiveColor)];
  if (!hasView("MenuView")) return <Host ignoreSafeArea="container" alignment="center" style={{ width: 44, height: 44, marginRight: sideDock ? 0 : 8 }}>
    <swiftUI.Button label={image ? undefined : label} systemImage={image ? undefined : indicator.symbol} onPress={() => Alert.alert("空间音频", "", [
      ...(onDisable ? [{ text: "关闭", onPress: onDisable }] : []),
      { text: "固定", onPress: () => onSelect(false) }, { text: "头部追踪", onPress: () => onSelect(true) }, { text: "取消", style: "cancel" },
    ])} modifiers={modifiers}>{image || undefined}</swiftUI.Button>
  </Host>;
  return <Host ignoreSafeArea="container" alignment="center" style={{ width: 44, height: 44, marginRight: sideDock ? 0 : 8 }}>
    <Menu label={image || label} systemImage={image ? undefined : indicator.symbol} modifiers={modifiers}>
      <Picker label="空间音频" selection={!spatialEnabled ? "off" : enabled ? "tracking" : "fixed"}
        onSelectionChange={(value: string) => value === "off" ? onDisable?.() : onSelect(value === "tracking")} modifiers={[pickerStyle("inline")]}>
        {!!onDisable && <Text modifiers={[tag("off")]}>关闭</Text>}
        <Text modifiers={[tag("fixed")]}>固定</Text>
        <Text modifiers={[tag("tracking")]}>头部追踪</Text>
      </Picker>
    </Menu>
  </Host>;
}

// A single native navigation stack stays mounted over the existing player.
// Its controlled path changes only presentation, never the audio engine.
export function IOSSettingsNavigation({ children, settings, onSettingsChange, onPlayerVisibilityChange, title, player, accent, theme, immersive = false, fullscreen = false }: {
  children: React.ReactElement; settings: boolean; onSettingsChange(value: boolean): void; onPlayerVisibilityChange?(visible: boolean): void;
  title: string; player: PlayerProps; accent: string; theme: "light" | "dark"; immersive?: boolean; fullscreen?: boolean;
}) {
  if (!swiftUI || !hasNativeIOSSettings) return children;
  if (nativeScreens) {
    const { ScreenStack, ScreenStackItem } = nativeScreens;
    const { Host } = swiftUI;
    if (__DEV__) console.info("[SDA UI] settings navigation: native page-owned UINavigationBar");
    return <ScreenStack style={{ flex: 1 }}>
      {/* NativeStack forbids decreasing activityState; UIKit owns push/pop visibility.
          Stack screens overlap at full size; flex siblings would split the viewport. */}
      <ScreenStackItem screenId="sda-home" activityState={2} freezeOnBlur={false} onWillDisappear={() => onPlayerVisibilityChange?.(false)} onAppear={() => onPlayerVisibilityChange?.(true)} testID="space-fullscreen-controller" statusBarStyle={immersive ? "light" : "auto"} statusBarHidden={fullscreen} homeIndicatorHidden={fullscreen} unstable_safeAreaEdges={fullscreen ? { top: false, right: false, bottom: false, left: false } : undefined}
        headerConfig={{ hidden: true, title }} contentStyle={{ flex: 1, backgroundColor: immersive ? "transparent" : PlatformColor("systemGroupedBackground") }} style={StyleSheet.absoluteFill}>
        {children}
      </ScreenStackItem>
      {settings && <ScreenStackItem screenId="sda-settings" activityState={2} stackPresentation="push"
        onDismissed={() => onSettingsChange(false)}
        headerConfig={{ hidden: true }}
        contentStyle={{ flex: 1, backgroundColor: PlatformColor("systemGroupedBackground") }} style={StyleSheet.absoluteFill}>
        <IOSNativePage screenId="sda-settings-content" title="设置" theme={theme} accent={accent}
          headerLeft={<IOSSettingsBackButton onPress={() => onSettingsChange(false)} />}>
          <Host style={{ flex: 1 }} colorScheme={theme}>
            <NativeSettingsForm player={player} onClose={() => onSettingsChange(false)} />
          </Host>
        </IOSNativePage>
      </ScreenStackItem>}
    </ScreenStack>;
  }
  return <>{children}<Modal visible={settings} animationType="slide" presentationStyle="fullScreen" onShow={() => onPlayerVisibilityChange?.(false)} onDismiss={() => onPlayerVisibilityChange?.(true)} onRequestClose={() => onSettingsChange(false)}>
    <IOSSettingsCompatibilityPage player={player} theme={theme} onClose={() => onSettingsChange(false)} />
  </Modal></>;
}

// Compatibility only for binaries without the UIKit navigation primitives.
// Keep the compatibility navigation row full-width with a balanced trailing
// spacer, so the title stays centered and the back button stays at the left.
function IOSSettingsCompatibilityPage({ player, theme, onClose }: {
  player: PlayerProps; theme: "light" | "dark"; onClose(): void;
}) {
  const appTheme = useAppTheme();
  const { width } = useWindowDimensions();
  if (!swiftUI) return null;
  const { Host, VStack, HStack, Button, Text } = swiftUI;
  const { frame, padding, font, buttonStyle, buttonBorderShape, labelStyle, controlSize, tint, accessibilityLabel, background } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  // One full-screen host owns the safe area. Only the background extends
  // behind system chrome; controls retain SwiftUI's safe-area positioning.
  // Splitting this into RN SafeAreaView + two hosts creates visible edge bands.
  return <View style={{ flex: 1, backgroundColor: PlatformColor("systemGroupedBackground") }}>
    <Host style={{ flex: 1 }} colorScheme={theme}>
      <VStack alignment="leading" spacing={0} modifiers={[
        frame({ maxWidth: width, alignment: "leading" }),
        background(PlatformColor("systemGroupedBackground"), { ignoresSafeAreaEdges: "all" }),
      ]}>
        <HStack spacing={0} modifiers={[padding({ horizontal: 16 }), frame({ maxWidth: width }), frame({ height: 52 })]}>
          <Button label="返回" systemImage="chevron.left" onPress={onClose} modifiers={[
            buttonStyle(settingsButtonStyle), buttonBorderShape("circle"), labelStyle("iconOnly"), controlSize("large"), tint(appTheme.accent),
            font({ size: 22, weight: "semibold" }), frame({ width: 44 }), frame({ minHeight: 44 }),
            frame({ width: 88, alignment: "leading" }), accessibilityLabel("返回播放器"),
          ]} />
          <Text modifiers={[font({ textStyle: "headline", weight: "semibold" }), frame({ maxWidth: width })]}>设置</Text>
          <Text modifiers={[frame({ width: 88 }), accessibilityLabel("")]}>{""}</Text>
        </HStack>
        <NativeSettingsForm player={player} onClose={onClose} />
      </VStack>
    </Host>
  </View>;
}

function NativeSettingsForm({ player: p, onClose }: { player: PlayerProps; onClose(): void }) {
  const appTheme = useAppTheme();
  if (!swiftUI) return null;
  const { TabView } = swiftUI;
  const { background, tabViewStyle, tint } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  return <TabView defaultSelection="device" modifiers={[
    tabViewStyle({ type: "automatic" }),
    tint(appTheme.accent),
    background(PlatformColor("systemGroupedBackground"), { ignoresSafeAreaEdges: "all" }),
  ]}>
    {IOS_SETTINGS_TABS.map(tab => <TabView.Tab key={tab.id} value={tab.id} label={tab.label} systemImage={tab.symbol}>
      <NativeSettingsPage category={tab.id} player={p} onClose={onClose} />
    </TabView.Tab>)}
  </TabView>;
}

function NativeSettingsPage({ player: p, onClose, category }: {
  player: PlayerProps; onClose(): void; category: IOSSettingsTabId;
}) {
  const appTheme = useAppTheme();
  const navigationPreferences = useNavigationPreferences();
  const display = sceneDisplayCapabilities();
  const { width } = useWindowDimensions();
  if (!swiftUI) return null;
  const { Form, Section, Picker, Text, Button, HStack } = swiftUI;
  const { disabled, tag, pickerStyle, tint, scrollContentBackground, background, frame, buttonStyle } = require("@expo/ui/swift-ui/modifiers") as typeof import("@expo/ui/swift-ui/modifiers");
  const audioDisabled = p.systemSpatial360RAActive || p.busy || p.authoredPlayback===true;
  const presetDisabled = audioDisabled || p.roomBusy || p.nearFieldBusy;
  const preset = renderingPresets.find(profile => isPresetSelected(p, profile));
  const canSetDiffuseField = !!p.setDiffuseFieldTuning || !!p.setListeningProfile;
  const canSetPerSourceDiffuseField = !!p.setPerSourceDiffuseField || !!p.setListeningProfile;
  const setDiffuseFieldTuning = async (enabled: boolean) => {
    try {
      if (p.setDiffuseFieldTuning) await p.setDiffuseFieldTuning(enabled);
      else if (p.setListeningProfile) await p.setListeningProfile(withDiffuseFieldTuning(p.listeningProfile, enabled));
      else return false;
      return true;
    } catch (error) {
      Alert.alert("扩散场调音未应用", error instanceof Error ? error.message : String(error));
      return false;
    }
  };
  const setPerSourceDiffuseField = async (enabled: boolean) => {
    try {
      if (p.setPerSourceDiffuseField) await p.setPerSourceDiffuseField(enabled);
      else if (p.setListeningProfile) await p.setListeningProfile(withPerSourceDiffuseField(p.listeningProfile, enabled));
      else return false;
      return true;
    } catch (error) {
      Alert.alert("逐声道／对象扩散场未应用", error instanceof Error ? error.message : String(error));
      return false;
    }
  };
  return <Form modifiers={[
    // The header owns the only title; the Form contains settings rows only.
    tint(appTheme.accent),
    scrollContentBackground("hidden"),
    // The native navigation bar owns the scroll-edge appearance in both orientations.
    background(PlatformColor("systemGroupedBackground"), { ignoresSafeAreaEdges: "all" }),
  ]}>
    {category === "device" && <><IOSOutputDeviceSettings /></>}
    {category === "playback" && <>
    <Section title="播放操作">
      <HStack spacing={12}>
        <Button label="重新播放" systemImage="arrow.counterclockwise" onPress={() => { onClose(); p.play(); }} modifiers={[buttonStyle("borderless"), frame({ maxWidth: width, minHeight: 44 }), disabled(p.busy || !p.selectedUri)]} />
        <Button label="停止播放" systemImage="stop.fill" role="destructive" onPress={() => { onClose(); p.stop(); }} modifiers={[buttonStyle("borderless"), frame({ maxWidth: width, minHeight: 44 }), disabled(p.busy || !p.playing)]} />
      </HStack>
    </Section>
    <Section title="歌词" footer={<Text>打开文件时便后台匹配逐词歌词，选歌后继续使用同一份结果；不上传音频，不写入歌曲或磁盘缓存。断网或没有匹配时继续显示本地歌词。</Text>}>
      <NativeSettingsToggle label="在线补全逐词歌词" isOn={navigationPreferences.onlineLyricsEnabled} onIsOnChange={navigationPreferences.setOnlineLyricsEnabled} />
    </Section>
    <Section title="封面" footer={<Text>{supportsEmbeddedMotionArtwork ? "默认使用静态封面。开启后，播放页静音循环播放文件内嵌的竖版动态封面；列表仍显示静态封面。仅竖屏隐藏顶部栏，人头按钮移到歌曲信息右侧，仍可从资料库打开设置。" : "此预览仅显示静态封面，动态封面需要原生版本。"}</Text>}>
      <NativeSettingsToggle label="动态封面" isOn={supportsEmbeddedMotionArtwork && navigationPreferences.motionArtwork} onIsOnChange={navigationPreferences.setMotionArtwork} disabled={!supportsEmbeddedMotionArtwork} modifiers={[disabled(!supportsEmbeddedMotionArtwork)]} />
      {navigationPreferences.motionArtwork && <NativeSettingsToggle label="隐藏竖屏播放页顶部栏" isOn={navigationPreferences.hideMotionArtworkHeader} onIsOnChange={navigationPreferences.setHideMotionArtworkHeader} disabled={!supportsEmbeddedMotionArtwork} modifiers={[disabled(!supportsEmbeddedMotionArtwork)]} />}
    </Section>
    <Section title="播放" footer={<Text>{p.authoredPlayback?"当前 SDAR 由文件混音参数控制，已写入音频的处理不重复执行。":"节目参考只衰减；已识别的空间节目另含 +1.8 dB 输出校准，仍受峰值保护。开启“对齐 Apple 响度”时采用 Apple Sound Check 的 −14 LUFS 固定目标，仍然只衰减；该目标在首个 PCM 前定值，不在播放中改变音量。"}</Text>}>
      <NativeSettingsToggle label="音量平衡" isOn={p.authoredPlayback?false:p.volumeBalanceEnabled} onIsOnChange={p.setVolumeBalance} disabled={p.busy||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||p.authoredPlayback===true)]} />
      <NativeSettingsToggle label="对齐 Apple 响度" isOn={p.volumeBalanceEnabled&&!p.authoredPlayback&&p.appleLoudnessEnabled} onIsOnChange={p.setAppleLoudness} disabled={p.busy||!p.volumeBalanceEnabled||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||!p.volumeBalanceEnabled||p.authoredPlayback===true)]} />
    </Section>
    </>}
    {category === "sound" && <>
    <Section title="杜比全景声" footer={<Text>{JOC_SPARSE_DESCRIPTION}</Text>}>
      <NativeSettingsToggle label={JOC_SPARSE_LABEL} isOn={p.jocSparsePredictorRestart} onIsOnChange={p.setJocSparsePredictorRestart} disabled={p.busy||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||p.authoredPlayback===true)]} />
    </Section>
    <Section title="声音增强" footer={<Text>{`根据位置与可用余量调整空间细节，分离直达声与反射、保留声源宽高，并增强环境包围感。开启头部追踪后补偿转头响应延迟；仅对 SDA 共享渲染生效，可配合音量平衡。${DIFFUSE_FIELD_DETAIL}。${DIFFUSE_FIELD_DESCRIPTION}${PER_SOURCE_DIFFUSE_FIELD_DETAIL}。${PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION}`}</Text>}>
      <Button label="个人 HRTF · 头耳扫描" systemImage="person.crop.square" onPress={showPersonalHrtfSettings} modifiers={[disabled(audioDisabled)]} />
      <Button label="耳机与个人试听校准" systemImage="ear" onPress={() => showListeningCalibration(p)} modifiers={[disabled(audioDisabled || !p.setListeningProfile)]} />
      <NativeSettingsToggle label={DIFFUSE_FIELD_LABEL} isOn={p.listeningProfile?.diffuseFieldTuning === true} onIsOnChange={setDiffuseFieldTuning} disabled={audioDisabled || !canSetDiffuseField} modifiers={[tint(appTheme.accent), disabled(audioDisabled || !canSetDiffuseField)]} />
      <NativeSettingsToggle label={`${PER_SOURCE_DIFFUSE_FIELD_LABEL}（需先开启完全扩散场调音）`} isOn={p.listeningProfile?.diffuseFieldTuning === true && p.listeningProfile?.perSourceDiffuseField === true} onIsOnChange={setPerSourceDiffuseField} disabled={audioDisabled || !canSetPerSourceDiffuseField || p.listeningProfile?.diffuseFieldTuning !== true} modifiers={[tint(appTheme.accent), disabled(audioDisabled || !canSetPerSourceDiffuseField || p.listeningProfile?.diffuseFieldTuning !== true)]} />
      <NativeSettingsToggle label="空间平衡" isOn={p.authoredPlayback?false:p.spatialEnhancementEnabled} onIsOnChange={p.setSpatialEnhancement} disabled={audioDisabled} modifiers={[tint(appTheme.accent), disabled(audioDisabled)]} />
    </Section>
    <Section title="360RA／Audio Vivid" footer={<Text>360RA / Audio Vivid：12 声道交给系统，旁路 SDA 共享渲染。修改后下一次播放生效，不中断当前歌曲。关闭后恢复 SDA Spatial 空间渲染，并非普通立体声下混。</Text>}>
      <NativeSettingsToggle label="系统空间音频 · 7.1.4" isOn={p.systemSpatial360RA} onIsOnChange={p.setSystemSpatial360RA} disabled={p.busy||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||p.authoredPlayback===true)]} />
    </Section>
    <Section title="ALAC 立体声" footer={<Text>上混由立体声生成环绕和高度声道，不是原生 Atmos 或独立对象。系统输出开启时，未上混提交 2.0，上混提交 7.1.4，旁路 SDA 共享渲染。上混播放中平滑切换，已缓冲音频播完后生效；系统输出开关下次播放生效；空间效果取决于输出设备及系统设置。</Text>}>
      <NativeSettingsToggle label="立体声上混 · 7.1.4" isOn={p.alacStereoUpmix} onIsOnChange={p.setAlacStereoUpmix} disabled={p.busy||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||p.authoredPlayback===true)]} />
      <NativeSettingsToggle label="立体声系统空间音频" isOn={p.systemSpatialStereo} onIsOnChange={p.setSystemSpatialStereo} disabled={p.busy||p.authoredPlayback===true} modifiers={[tint(appTheme.accent), disabled(p.busy||p.authoredPlayback===true)]} />
    </Section>
    <Section title="空间渲染" footer={<Text>{preset?.description || "当前使用自定义渲染设置。"} 切换预设保留播放进度与播放 / 暂停状态；加载时可能短暂缓冲。</Text>}>
      <Picker label="渲染预设" selection={preset?.id || "custom"} onSelectionChange={(id: string) => { if (renderingPresets.some(profile => profile.id === id)) p.setRenderingPreset(id); }} modifiers={[pickerStyle("menu"), disabled(presetDisabled)]}>
        {!preset && <Text modifiers={[tag("custom")]}>自定义</Text>}
        {renderingPresets.map(profile => <Text key={profile.id} modifiers={[tag(profile.id)]}>{profile.label}</Text>)}
      </Picker>
    </Section>
    {sharedRenderProfile.spatialCues !== false && <Section title="空间线索强度" footer={<Text>仅调节 SDA / KU100 额外空间线索，不调整主音量或干声增益。播放中平滑切换，不暂停或重新播放；已缓冲的声音播放完后生效。系统空间音频旁路时仅保存设置，恢复 SDA 渲染后生效。</Text>}>
      <Picker label="辅助空间效果" selection={String(p.spatialCueDb)} onSelectionChange={(value: string) => p.setSpatialCueDb(Number(value))} modifiers={[pickerStyle("menu"), disabled(p.spatialCueBusy || p.busy)]}>
        {[0, -3, -6, -9, -12].map(db => <Text key={db} modifiers={[tag(String(db))]}>{`${db} dB${db === -6 ? " · 默认" : ""}`}</Text>)}
      </Picker>
    </Section>}
    </>}
    {category === "interface" && <>
    {Platform.OS === "ios" && !Platform.isPad && <Section title="界面布局" footer={<Text>竖屏使用平板布局，横屏只改为模糊背景，封面保持原样；关闭恢复原有样式。</Text>}>
      <NativeSettingsToggle label="平板风格界面" isOn={navigationPreferences.tabletPortraitLayout} onIsOnChange={navigationPreferences.setTabletPortraitLayout} />
    </Section>}
    <Section title="界面" footer={<Text>横屏时在所选侧的下角显示导航栏，长按后滑动选择，竖屏保持底部导航。</Text>}>
      <NativeSettingsToggle label="横屏侧边导航" isOn={navigationPreferences.landscapeSideTabs} onIsOnChange={navigationPreferences.setLandscapeSideTabs} />
      <Picker label="导航栏位置" selection={navigationPreferences.sideTabPosition} onSelectionChange={(value: string) => { if (value === "left" || value === "right") navigationPreferences.setSideTabPosition(value); }} modifiers={[pickerStyle("menu")]}>
        <Text modifiers={[tag("left")]}>左边</Text>
        <Text modifiers={[tag("right")]}>右边</Text>
      </Picker>
    </Section>
    <Section title="空间视图" footer={<Text>开启纸盒 VR 后，空间全屏使用横屏双眼画面；回中和镜片校准在全屏内操作。 在空间标签页使用 柔光背景与彩色声源标记。默认以 60fps 显示。支持的设备可开启 120fps；实际刷新率由系统电源与温度策略决定。</Text>}>
      <NativeSettingsToggle label="炫彩风格" isOn={navigationPreferences.immersiveSpace} onIsOnChange={navigationPreferences.setImmersiveSpace} />
      <NativeSettingsToggle label="纸盒 VR" isOn={navigationPreferences.cardboard.enabled} onIsOnChange={enabled => navigationPreferences.setCardboard({ ...navigationPreferences.cardboard, enabled })} />
      <NativeSettingsToggle label="显示声道音箱" isOn={navigationPreferences.showChannelSpeakers} onIsOnChange={navigationPreferences.setShowChannelSpeakers} />
      <NativeSettingsToggle label="120fps 空间视图" isOn={display.supports120 && navigationPreferences.space120Fps} onIsOnChange={navigationPreferences.setSpace120Fps} disabled={!display.supports120} modifiers={[disabled(!display.supports120)]} />
      {!display.supports120 && <Text>此设备或当前版本仅支持 60fps 空间视图</Text>}
    </Section>
    <Section title="主题色">
      <Picker label="角色代表色" selection={appTheme.id} onSelectionChange={(value: string) => { if (validTheme(value)) appTheme.setTheme(value); }} modifiers={[pickerStyle("menu")]}>{CHARACTER_THEMES.map(t => <Text key={t.id} modifiers={[tag(t.id)]}>{t.name}</Text>)}</Picker>
    </Section>
    </>}
    {category === "system" && <>
    <Section title="应用与输出">
      <Text>外观 · 跟随系统</Text>
      <Text>{"音频输出：" + (p.playing ? p.renderingStatus : "等待播放")}</Text>
      <Text>{p.systemSpatial360RAActive && p.outputChannels === 12 ? "48 kHz · 浮点 PCM · 7.1.4" : "48 kHz · 浮点 PCM · 双声道"}</Text>
      <Button label="关于 SDA" systemImage="info.circle" onPress={() => Alert.alert("SDA", "Spatial Decoder Atelier\n本机空间音频播放器")} />
    </Section>
    <RemoteDiagnosticsSettings />
    </>}
  </Form>;
}

function RemoteDiagnosticsSettings() {
  const engine = (globalThis as any).expo?.modules?.SdaEngine;
  const [enabled, setEnabled] = useState(() => engine?.diagnosticsEnabled?.() === true);
  const [status, setStatus] = useState("已关闭");
  useEffect(() => { const timer = setInterval(() => setStatus(engine?.diagnosticsStatus?.() ?? "原生模块未更新"), 1000); return () => clearInterval(timer); }, [engine]);
  if (!swiftUI) return null;
  const { Section, Text } = swiftUI;
  const save = (next: boolean) => {
    try {
      if (!engine?.configureDiagnostics) throw new Error("请更新原生模块");
      engine.configureDiagnostics(next);
      setEnabled(next);
      return true;
    } catch (error) {
      Alert.alert("远程诊断", error instanceof Error ? error.message : String(error));
      return false;
    }
  };
  return <Section title="远程诊断" footer={<Text>{status}</Text>}>
    <NativeSettingsToggle label="远程诊断服务" isOn={enabled} onIsOnChange={save} />
    <Text>开启后，同网络设备可读取播放状态、姿态和性能数据。不提供音频、歌曲名或文件路径；每次启动默认关闭。</Text>
  </Section>;
}
