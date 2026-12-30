import { useHeadphoneDebug } from "./headphone-debug";
import { useHeadphoneProfiles } from "./headphone-profiles";
import { showListeningCalibration } from "./listening-calibration";
import { sceneDisplayCapabilities } from "./scene-display";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { androidHeaderLayout } from "./android-chrome-model";
import {
  ANDROID_SETTINGS_TABS, ANDROID_SETTINGS_TAB_BAR_HEIGHT, AndroidGlassToggle, AndroidPageHeader,
  AndroidSettingsTabs, hasAndroidChrome, type AndroidSettingsTabId,
} from "./AndroidChrome";
import { useNavigationPreferences } from "./navigation-preferences";
import { supportsEmbeddedMotionArtwork } from "./motion-artwork-capability";
import renderExperiment from "../ios-experiments/active.json";
import { androidMaterialTheme } from "./android-material-theme";
import { CHARACTER_THEMES, useAppTheme } from "./app-theme";
import React from "react";
import { Alert, Modal, Platform, Pressable, ScrollView, StyleSheet, Switch, Text, View, type ScrollViewInstance } from "react-native";
import type { PlayerProps } from "./RemotePlayer";
import { AndroidSymbol } from "./AndroidSymbol";
import { AndroidThemeMenu } from "./AndroidThemeMenu";
import { AndroidGlassSettingsButton } from "./AndroidGlassSettingsButton";
import { isPresetSelected } from "./ios-ui-model";
import renderingPresets from "../rendering-presets.json";
import { DIFFUSE_FIELD_DESCRIPTION, DIFFUSE_FIELD_DETAIL, DIFFUSE_FIELD_LABEL, PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION, PER_SOURCE_DIFFUSE_FIELD_DETAIL, PER_SOURCE_DIFFUSE_FIELD_LABEL, withDiffuseFieldTuning, withPerSourceDiffuseField } from "./listening-profile";
const compose: typeof import("@expo/ui/jetpack-compose") | null = Platform.OS === "android" && (globalThis as any).expo?.modules?.ExpoUI
  ? require("@expo/ui/jetpack-compose") : null;

export function AndroidSettings({ player: p, dark, onClose, phoneLayoutOptions = true }: { player: PlayerProps; dark: boolean; onClose(): void; phoneLayoutOptions?: boolean }) {
  const headphoneDebug = useHeadphoneDebug();
  const headphone = useHeadphoneProfiles();
  const appTheme = useAppTheme();
  const insets = useSafeAreaInsets();
  const header = androidHeaderLayout(insets.top);
  const navigation = useNavigationPreferences();
  const display = sceneDisplayCapabilities();
  const engine = (globalThis as any).expo?.modules?.SdaEngine;
  const [diagnosticsEnabled, setDiagnosticsEnabled] = React.useState(() => engine?.diagnosticsEnabled?.() === true);
  const [diagnosticsStatus, setDiagnosticsStatus] = React.useState("已关闭");
  const [diagnosticsAddresses, setDiagnosticsAddresses] = React.useState("");
  React.useEffect(() => {
    const refresh = () => {
      setDiagnosticsEnabled(engine?.diagnosticsEnabled?.() === true);
      setDiagnosticsStatus(engine?.diagnosticsStatus?.() ?? "原生模块未更新");
      setDiagnosticsAddresses(engine?.diagnosticsAddresses?.() ?? "");
    };
    refresh();
    const timer = setInterval(refresh, 1000);
    return () => clearInterval(timer);
  }, [engine]);
  const configureDiagnostics = (enabled: boolean) => {
    try {
      if (!engine?.configureDiagnostics) throw new Error("请更新原生模块");
      engine.configureDiagnostics(enabled);
      setDiagnosticsEnabled(enabled);
      setDiagnosticsStatus(engine.diagnosticsStatus?.() ?? "正在启动");
    } catch (error) { Alert.alert("远程诊断", error instanceof Error ? error.message : String(error)); }
  };
  const [scrolled, setScrolled] = React.useState(false);
  const [activeTab, setActiveTab] = React.useState<AndroidSettingsTabId>("device");
  const scrollRef = React.useRef<ScrollViewInstance>(null);
  const [selection, setSelection] = React.useState<null | { title: string; options: { id: string; label: string }[]; selected: string; choose(id: string): void }>(null);
  const c = androidMaterialTheme(appTheme.id, dark);
  const preset = renderingPresets.find(profile => isPresetSelected(p, profile));
  const audioDisabled = p.busy || p.systemSpatial360RAActive || p.authoredPlayback===true;
  const presetDisabled = audioDisabled || p.roomBusy || p.nearFieldBusy;
  const setDiffuseFieldTuning = (enabled: boolean) => {
    if (!p.setListeningProfile) return;
    void p.setListeningProfile(withDiffuseFieldTuning(p.listeningProfile, enabled))
      .catch(error => Alert.alert("扩散场调音未应用", error instanceof Error ? error.message : String(error)));
  };
  const setPerSourceDiffuseField = (enabled: boolean) => {
    if (!p.setListeningProfile) return;
    void p.setListeningProfile(withPerSourceDiffuseField(p.listeningProfile, enabled))
      .catch(error => Alert.alert("逐声道／对象扩散场未应用", error instanceof Error ? error.message : String(error)));
  };
  const text = (value: string, muted = false, style: object = {}) => <Text style={[{ color: muted ? c.muted : c.ink }, style]}>{value}</Text>;
  const separator = () => null;
  const section = (title: string, children: React.ReactNode, footer?: string) => <View style={s.section}>
    <Text style={[s.heading, { color: c.primary }]}>{title}</Text><View style={s.group}>{children}</View>
    {!!footer && text(footer, true, s.footer)}
  </View>;
  const toggle = (title: string, value: boolean, onChange: (value: boolean) => void, disabled: boolean, subtitle?: string) => <View style={[s.row, { opacity: disabled ? .45 : 1 }]}>
    <View style={s.copy}>{text(title, false, s.title)}{!!subtitle && text(subtitle, true, s.subtitle)}</View>
    {hasAndroidChrome ? <AndroidGlassToggle label={title} value={value} onChange={onChange} disabled={disabled} dark={dark} accent={c.primary} /> : compose ? <View accessibilityLabel={title} style={{ width: 60, height: 48 }}><compose.Host style={{ width: 60, height: 48 }} colorScheme={dark ? "dark" : "light"} seedColor={appTheme.accent}>
      <compose.Switch value={value} enabled={!disabled} onCheckedChange={onChange} colors={{ checkedTrackColor: c.primary, checkedThumbColor: c.onPrimary, uncheckedTrackColor: c.panel, uncheckedThumbColor: c.muted, uncheckedBorderColor: c.muted }} />
    </compose.Host></View> : <Switch accessibilityLabel={title} disabled={disabled} value={value} onValueChange={onChange}
      trackColor={{ false: c.line, true: c.primary }} thumbColor={value ? c.onPrimary : c.muted} />}
  </View>;
  const menu = (title: string, value: string, options: { id: string; label: string }[], selected: string, choose: (id: string) => void, disabled = false) =>
    <Pressable accessibilityRole="button" accessibilityLabel={`${title}，${value}`} accessibilityState={{ disabled }} disabled={disabled}
      onPress={() => setSelection({ title, options, selected, choose })}
      android_ripple={{ color: dark ? "#ffffff18" : "#7799CC18" }}
      style={({ pressed }) => [s.row, { opacity: disabled ? .45 : pressed ? .6 : 1 }]}>
      <View style={s.copy}>{text(title, false, s.title)}{text(value, true, s.subtitle)}</View><AndroidSymbol name="chevron.right" size={24} color={c.muted} />
    </Pressable>;
  const action = (label: string, symbol: string, callback: () => void, disabled: boolean, destructive = false) => <Pressable
    accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} onPress={() => { onClose(); callback(); }}
    style={({ pressed }) => [s.action, { opacity: disabled ? .38 : pressed ? .7 : 1, backgroundColor: destructive ? "transparent" : c.container, borderColor: destructive ? c.line : "transparent" }]}>
    <AndroidSymbol name={symbol} size={19} color={destructive ? c.error : c.onContainer} />
    <Text style={{ color: destructive ? c.error : c.onContainer, fontSize: 14, fontWeight: "500" }}>{label}</Text>
  </Pressable>;
  const category = (id: AndroidSettingsTabId, children: React.ReactNode) => <View style={{ display: activeTab === id ? "flex" : "none" }}>{children}</View>;
  const selectTab = (index: number) => {
    const tab = ANDROID_SETTINGS_TABS[index];
    if (tab && tab.id !== activeTab) setActiveTab(tab.id);
  };
  React.useEffect(() => {
    scrollRef.current?.scrollTo({ y: 0, animated: false });
    setScrolled(false);
  }, [activeTab]);
  return <View style={[StyleSheet.absoluteFill, { backgroundColor: c.bg }]} accessibilityViewIsModal>
    {!hasAndroidChrome && <View style={[s.header, { backgroundColor: c.bg }]}>
      <View style={s.back}><AndroidGlassSettingsButton back onPress={onClose} /></View>
      <Text accessibilityRole="header" style={[s.headerTitle, { color: c.ink }]}>设置</Text>
    </View>}
    <ScrollView ref={scrollRef} showsVerticalScrollIndicator scrollEventThrottle={32} onScroll={event => setScrolled(event.nativeEvent.contentOffset.y > 1)}
      contentContainerStyle={[s.content, hasAndroidChrome && { paddingTop: header.height }, { paddingBottom: 32 + insets.bottom + ANDROID_SETTINGS_TAB_BAR_HEIGHT }]}
      scrollIndicatorInsets={{ top: hasAndroidChrome ? header.height : 0, bottom: insets.bottom + ANDROID_SETTINGS_TAB_BAR_HEIGHT }}>
      {category("device", <>
      {section("当前输出设备", <>
        <View style={s.row}><View style={s.copy}>{text(headphone.state?.route.name || "等待原生耳机配置模块", false, s.title)}
          {text(`${headphone.state?.route.uid.startsWith("session:") ? "会话标识" : "设备 ID"}：${headphone.state?.route.uid || "暂无"}`, true, s.subtitle)}</View></View>
        {menu("此设备的声音配置", headphone.state?.profiles.find(profile => profile.id === headphone.state?.baseline)?.name || "原始输出",
          [{ id: "reference", label: "原始输出" }, ...(headphone.state?.profiles || []).map(profile => ({ id: profile.id, label: `${profile.name} · ${profile.id.slice(0, 8)}` }))],
          headphone.state?.baseline || "reference", id => { void headphone.bind(id); }, headphone.busy || !headphone.state?.route.uid || !headphone.state.route.singleOutput)}
        <View style={s.row}>{text(headphone.status, true, s.subtitle)}</View>
        <Pressable style={s.row} disabled={headphone.busy || !headphone.state} onPress={() => { void headphone.importFile(); }}>
          {text(headphone.busy ? "正在处理…" : "导入 .sdaheadphone", false, s.title)}</Pressable>
        {!!headphone.state?.selected && <>
          <View style={s.row}><View style={s.copy}>{text(`作者：${headphone.state.selected.meta.author} · 版本：${headphone.state.selected.id.slice(0, 12)}`, true, s.subtitle)}{text(Object.entries(headphone.state.selected.meta.conditions).map(([key, value]) => `${key}: ${value}`).join("\n"), true, s.subtitle)}{text(`${headphone.state.selected.preampDb.toFixed(2)} dB · ${headphone.state.selected.bands.length} 个频段 · 参数只读`, true, s.subtitle)}
            {text(headphone.state.selected.bands.map(band => `${band.kind} · ${band.frequencyHz.toFixed(0)} Hz · Q ${band.q.toFixed(2)} · ${band.gainDb.toFixed(2)} dB`).join("\n"), true, s.subtitle)}</View></View>
          {!!headphone.state.selected.monitor&&<Pressable style={s.row} onPress={()=>Alert.alert("监听参数（只读，原生执行）",JSON.stringify(headphone.state!.selected!.monitor,null,2))}>{text("监听参数（只读）",false,s.title)}</Pressable>}
          <Pressable style={s.row} onPress={() => Alert.alert("来源与许可", JSON.stringify({ sources: headphone.state!.selected!.sources, licenses: headphone.state!.selected!.licenses }, null, 2))}>{text("来源与许可", false, s.title)}</Pressable>
          <Pressable style={s.row} disabled={headphone.busy} onPress={() => { void headphone.exportFile(); }}>{text("分享配置原文件", false, s.title)}</Pressable>
          {!headphone.state.profiles.find(profile => profile.id === headphone.state!.selected!.id)?.builtin && <Pressable style={s.row} disabled={headphone.busy} onPress={headphone.remove}>{text("删除此配置", false, s.title)}</Pressable>}
        </>}
      </>, "先导入，再绑定当前输出。手机参数只读，电脑负责编辑。名称不参与识别，设备 ID 变化后重新绑定。无法获取设备标识时仅本次会话使用；USB 标识可能属于适配器。打开歌曲不检测耳机、不分析歌曲。")}
      {section("电脑调试耳机配置", <>
        {toggle("允许电脑调试", headphoneDebug.state?.enabled || false, value => { void headphoneDebug.configure(value); }, headphoneDebug.busy || !headphoneDebug.state)}
        {headphoneDebug.state?.enabled && <>
          <View style={s.row}><View style={s.copy}>{text((headphoneDebug.state.addresses || []).map(host => `${host}:${headphoneDebug.state!.port}`).join("\n"), false, s.subtitle)}
            {text(`配对码：${headphoneDebug.state.code}`, false, s.title)}{text(`SHA-256：${headphoneDebug.state.fingerprint}`, true, s.subtitle)}</View></View>
          <Pressable style={s.row} onPress={() => { void headphoneDebug.copy(); }}>{text("复制连接信息", false, s.title)}</Pressable>
          {!!headphoneDebug.state.pending && <>
            <View style={s.row}>{text(`${headphoneDebug.state.pending.name} 请求连接`, false, s.title)}</View>
            <Pressable style={s.row} onPress={() => { void headphoneDebug.approve(true); }}>{text("允许此电脑调试", false, s.title)}</Pressable>
            <Pressable style={s.row} onPress={() => { void headphoneDebug.approve(false); }}>{text("拒绝", false, s.title)}</Pressable>
          </>}
          <View style={s.row}>{text(headphoneDebug.state.connected ? "已连接 · 手机参数只读" : "等待电脑连接", true, s.subtitle)}</View>
        </>}
      </>, "电脑按手机 IP 连接；复制连接信息，在电脑耳机适配页粘贴并在手机允许。电脑编辑，手机只读试听。未写入的预览在断线、换耳机或进入后台时恢复正式配置。")}
      </>)}
      {category("playback", <>
      {section("播放操作", <View style={s.actions}>
        {action("重新播放", "arrow.counterclockwise", p.play, p.busy || !p.selectedUri)}
        {action("停止播放", "stop.fill", p.stop, p.busy || !p.playing, true)}
      </View>)}
      {section("歌词", toggle("在线补全逐词歌词", navigation.onlineLyricsEnabled, navigation.setOnlineLyricsEnabled, false), "打开文件时便后台匹配逐词歌词，选歌后继续使用同一份结果；不上传音频，不写入歌曲或磁盘缓存。断网或没有匹配时继续显示本地歌词。")}
      {section("封面", <>{toggle("动态封面", supportsEmbeddedMotionArtwork && navigation.motionArtwork, navigation.setMotionArtwork, !supportsEmbeddedMotionArtwork)}{navigation.motionArtwork && <>{separator()}{toggle("隐藏竖屏播放页顶部栏", navigation.hideMotionArtworkHeader, navigation.setHideMotionArtworkHeader, !supportsEmbeddedMotionArtwork)}</>}</>, supportsEmbeddedMotionArtwork ? "默认使用静态封面；开启后仅播放页静音循环播放内嵌竖版视频，列表仍显示静态封面。仅竖屏隐藏顶部栏，人头按钮移到歌曲信息右侧，仍可从资料库打开设置。" : "此预览仅显示静态封面，动态封面需要原生版本。")}
      {section("播放", <>
        {toggle("音量平衡", p.authoredPlayback?false:p.volumeBalanceEnabled, p.setVolumeBalance, p.busy||p.authoredPlayback===true)}{separator()}
        {toggle("对齐 Apple 响度", p.volumeBalanceEnabled&&!p.authoredPlayback&&p.appleLoudnessEnabled, p.setAppleLoudness, p.busy||!p.volumeBalanceEnabled||p.authoredPlayback===true, "按曲目固定响度元数据以 −14 LUFS 为目标，只衰减；首帧前定值，不在播放中改变音量")}
      </>, p.authoredPlayback?"当前 SDAR 由文件混音参数控制，已写入音频的处理不重复执行。":"节目参考只衰减；已识别的空间节目另含 +1.8 dB 输出校准，仍受峰值保护。Audio Vivid 在导入时完成整曲响度分析，播放、定位和重复播放使用同一参考。")}
      </>)}
      {category("sound", <>
      {section("声音增强", <>{menu("耳机与个人试听校准", "四步试听与前后对比", [{id:"start",label:"开始试听"}], "", () => showListeningCalibration(p), audioDisabled || !p.setListeningProfile)}{separator()}{toggle(DIFFUSE_FIELD_LABEL, p.listeningProfile?.diffuseFieldTuning === true, setDiffuseFieldTuning, audioDisabled || !p.setListeningProfile, DIFFUSE_FIELD_DETAIL)}{separator()}{toggle(PER_SOURCE_DIFFUSE_FIELD_LABEL, p.listeningProfile?.diffuseFieldTuning === true && p.listeningProfile?.perSourceDiffuseField === true, setPerSourceDiffuseField, audioDisabled || !p.setListeningProfile || p.listeningProfile?.diffuseFieldTuning !== true, PER_SOURCE_DIFFUSE_FIELD_DETAIL)}{separator()}{toggle("空间平衡", p.authoredPlayback?false:p.spatialEnhancementEnabled, p.setSpatialEnhancement, audioDisabled)}</>,
        `根据位置与可用余量调整空间细节，分离直达声与反射、保留声源宽高，并增强环境包围感。开启头部追踪后补偿转头响应延迟；仅对 SDA 共享渲染生效，可配合音量平衡。${DIFFUSE_FIELD_DESCRIPTION}${PER_SOURCE_DIFFUSE_FIELD_DESCRIPTION}`)}
      {section("360 Reality Audio", <View style={s.row}><View style={s.copy}>{text("系统空间音频", false, s.title)}{text("Android 系统多声道输出尚未接通", true, s.subtitle)}</View></View>,
        "360RA 文件仍可通过 SDA Spatial 双耳渲染播放。此项不是 Apple 系统空间音频的等价实现。")}
      {section("ALAC 立体声", toggle("立体声上混 · 7.1.4", p.alacStereoUpmix, p.setAlacStereoUpmix, audioDisabled),
        "直接使用 SDA 共享上混处理，经共享 HRTF 渲染为双声道。不是原生 Atmos 或独立对象；播放中平滑切换，已缓冲音频播完后生效。")}
      {section("空间渲染", <>
        {menu("渲染预设", preset?.label || "自定义", renderingPresets.map(profile => ({ id: profile.id, label: profile.label })), preset?.id || "custom", p.setRenderingPreset, presetDisabled)}
      </>, `${preset?.description || "当前使用自定义渲染设置。"} 切换预设保留播放进度与播放 / 暂停状态；加载时可能短暂缓冲。`)}
      {renderExperiment.spatialCues !== false && section("空间线索强度", menu("辅助空间效果", `${p.spatialCueDb} dB`, [0, -3, -6, -9, -12].map(db => ({ id: String(db), label: `${db} dB${db === -6 ? " · 默认" : ""}` })), String(p.spatialCueDb),
        id => p.setSpatialCueDb(Number(id)), p.spatialCueBusy || p.busy),
        "仅调节额外空间线索，不改变主音量或干声增益。播放中平滑切换，已缓冲的声音播放完后生效。")}
      </>)}
      {category("interface", <>
      {phoneLayoutOptions && section("界面布局", toggle("平板风格界面", navigation.tabletPortraitLayout, navigation.setTabletPortraitLayout, false), "竖屏使用平板布局，横屏只改为模糊背景，封面保持原样；关闭恢复原有样式。")}
      {section("导航栏", <>
        {toggle("横屏侧边导航栏", navigation.landscapeSideTabs, navigation.setLandscapeSideTabs, false)}
        {navigation.landscapeSideTabs && menu("侧边导航栏位置", navigation.sideTabPosition === "left" ? "左边" : "右边",
          [{ id: "left", label: "左边" }, { id: "right", label: "右边" }], navigation.sideTabPosition,
          value => { if (value === "left" || value === "right") navigation.setSideTabPosition(value); })}
      </>, "横屏时将导航栏放在侧边；默认在右边，竖屏仍使用底部导航栏。")}
      {section("空间视图", <>{toggle("炫彩风格", navigation.immersiveSpace, navigation.setImmersiveSpace, false)}{toggle("纸盒 VR", navigation.cardboard.enabled, enabled => navigation.setCardboard({ ...navigation.cardboard, enabled }), false, "空间全屏时横屏双眼显示，支持回中和镜片校准")}{toggle("显示声道音箱", navigation.showChannelSpeakers, navigation.setShowChannelSpeakers, false, "显示原有音箱模型，帮助辨认声道方位")}{toggle("120fps 空间视图", display.supports120 && navigation.space120Fps, navigation.setSpace120Fps, !display.supports120, display.supports120 ? "支持的设备可请求 120Hz，实际刷新率由系统决定" : "此设备或当前版本仅支持 60fps 空间视图")}</>, "在空间标签页使用 柔光背景与彩色声源标记；保留旋转、缩放和对象显示操作。") }
      {section("主题色", <AndroidThemeMenu dark={dark} onFallbackOpen={() => setSelection({ title: "主题色", options: CHARACTER_THEMES.map(item => ({ id: item.id, label: item.name })), selected: appTheme.id, choose: id => { const theme = CHARACTER_THEMES.find(item => item.id === id); if (theme) appTheme.setTheme(theme.id); } })} />)}
      </>)}
      {category("system", <>
      {section("应用与输出", <>
        <View style={s.row}>{text("外观 · 跟随系统", false, s.title)}</View>{separator()}
        <View style={s.row}><View style={s.copy}>{text("音频输出：" + (p.playing ? p.renderingStatus : "等待播放"), false, s.output)}{text("48 kHz · 浮点 PCM · 双声道", true, s.subtitle)}</View></View>{separator()}
        <Pressable accessibilityRole="button" accessibilityLabel="关于 SDA" onPress={() => Alert.alert("SDA", "Spatial Decoder Atelier\n本机空间音频播放器")} style={s.row}>
          <View style={s.about}><AndroidSymbol name="info.circle" size={24} color={c.muted} /><Text style={{ color: c.ink, fontSize: 16 }}>关于 SDA</Text></View><AndroidSymbol name="chevron.right" size={24} color={c.muted} />
        </Pressable>
      </>)}
      {section("远程诊断", <>
        {toggle("远程诊断服务", diagnosticsEnabled, configureDiagnostics, !engine?.configureDiagnostics)}
        <View style={s.row}><View style={s.copy}>
          {text(diagnosticsStatus, true, s.subtitle)}
          {diagnosticsEnabled && !!diagnosticsAddresses && text("本机地址：" + diagnosticsAddresses, true, s.subtitle)}
        </View></View>
      </>, "开启后，通过手机的 Tailscale 或局域网 IP 访问 8765 端口的 /diagnostics。仅提供播放状态、姿态与性能数据，不含音频、歌名或文件路径；每次启动默认关闭。")}
      </>)}
    </ScrollView>
    <View pointerEvents="box-none" style={[s.tabDock, { bottom: insets.bottom }]}>
      <AndroidSettingsTabs selected={ANDROID_SETTINGS_TABS.findIndex(tab => tab.id === activeTab)} onSelect={selectTab}
        dark={dark} accent={c.primary} backgroundColor={c.bg} />
    </View>
    {hasAndroidChrome && <AndroidPageHeader title="设置" dark={dark} backgroundColor={c.bg} scrolled={scrolled} onAction={onClose} back style={{ position: "absolute", top: 0 }} />}
    <Modal transparent statusBarTranslucent navigationBarTranslucent visible={selection !== null} animationType="fade" onRequestClose={() => setSelection(null)}>
      <View style={s.scrim}>
        <Pressable accessibilityLabel="取消选择" onPress={() => setSelection(null)} style={StyleSheet.absoluteFill} />
        <View style={[s.dialog, { backgroundColor: c.panel }]} accessibilityViewIsModal>
          <Text accessibilityRole="header" style={{ color: c.ink, padding: 24, fontSize: 24, lineHeight: 32 }}>{selection?.title}</Text>
          <ScrollView>{selection?.options.map(option => <Pressable key={option.id} accessibilityRole="radio" accessibilityState={{ checked: option.id === selection.selected }}
            onPress={() => { const choose = selection.choose; setSelection(null); choose(option.id); }} android_ripple={{ color: dark ? "#ffffff18" : "#7799CC18" }} style={[s.row, { justifyContent: "flex-start" }]}>
            <View style={[s.radio, { borderColor: option.id === selection.selected ? c.primary : c.muted }]}>{option.id === selection.selected && <View style={[s.radioDot, { backgroundColor: c.primary }]} />}</View>{text(option.label, false, s.title)}
          </Pressable>)}</ScrollView>
          <Pressable accessibilityRole="button" onPress={() => setSelection(null)} style={s.cancel}><Text style={{ color: c.primary, fontSize: 14, fontWeight: "500" }}>取消</Text></Pressable>
        </View>
      </View>
    </Modal>
  </View>;
}

const s = StyleSheet.create({
  header: { height: 64, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 8 },
  back: { width: 48, height: 48, alignItems: "center", justifyContent: "center" }, headerTitle: { fontSize: 22, fontWeight: "400" },
  content: { paddingTop: 4, paddingBottom: 32 }, section: { marginTop: 16 },
  heading: { fontSize: 14, fontWeight: "500", lineHeight: 20, marginHorizontal: 24, marginBottom: 8 }, group: {},
  footer: { fontSize: 12, lineHeight: 18, marginHorizontal: 24, marginTop: 8, marginBottom: 12 },
  row: { minHeight: 64, paddingVertical: 12, paddingHorizontal: 24, flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 16 },
  title: { fontSize: 16, lineHeight: 24, flexShrink: 1 }, subtitle: { fontSize: 14, lineHeight: 20, marginTop: 2 }, copy: { flex: 1 },
  value: { flexShrink: 1, flexDirection: "row", alignItems: "center", gap: 5 }, valueText: { fontSize: 16, lineHeight: 22, flexShrink: 1 },
  actions: { flexDirection: "row", gap: 12, paddingHorizontal: 24 }, action: { flex: 1, minHeight: 48, borderRadius: 24, borderWidth: 1, flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 8 },
  output: { fontSize: 16, lineHeight: 22 }, about: { flexDirection: "row", alignItems: "center", gap: 8 },
  tabDock: { position: "absolute", left: 0, right: 0, paddingHorizontal: 16, zIndex: 2 },
  scrim: { flex: 1, justifyContent: "center", paddingHorizontal: 28, backgroundColor: "rgba(0,0,0,.32)" }, dialog: { borderRadius: 28, maxHeight: "70%", overflow: "hidden" },
  radio: { width: 20, height: 20, borderRadius: 10, borderWidth: 2, alignItems: "center", justifyContent: "center" }, radioDot: { width: 10, height: 10, borderRadius: 5 },
  cancel: { minHeight: 48, alignSelf: "flex-end", justifyContent: "center", paddingHorizontal: 24, marginBottom: 8 },
});
