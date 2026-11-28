import React from "react";
import { Platform, Pressable, StyleSheet, Text, View } from "react-native";
import { AndroidSymbol } from "./AndroidSymbol";
import { swiftUI } from "./IOSSystemTabs";
import { iosMajorVersion } from "./ios-platform-version";
import { useNavigationPreferences } from "./navigation-preferences";

function LyricOptionIcon({ name, enabled }: { name: "textformat.abc" | "translate"; enabled: boolean }) {
  const color = enabled ? "#ffffff" : "rgba(255,255,255,.5)";
  if (Platform.OS === "android") return <AndroidSymbol name={name} color={color} size={22} />;
  const symbol = name === "translate" && iosMajorVersion(Platform.Version) < 18 ? "character.bubble" : name;
  const native = !!swiftUI && !!(globalThis as any).expo?.getViewConfig?.("ExpoUI", "ImageView");
  return <View pointerEvents="none" accessible={false} accessibilityElementsHidden style={styles.icon}>
    {native && swiftUI ? <swiftUI.Host colorScheme="dark" style={styles.icon}>
      <swiftUI.Image systemName={symbol} size={22} color={color} />
    </swiftUI.Host> : <Text style={{ color, fontSize: name === "translate" ? 14 : 13, fontWeight: "600" }}>{name === "translate" ? "文A" : "ABC"}</Text>}
  </View>;
}

/** Shared display preferences; toggling never changes lyric text or audio time. */
export function LyricsDisplayControls() {
  const preferences = useNavigationPreferences();
  const options = [
    { id: "romanization", label: "罗马音", name: "textformat.abc" as const, enabled: preferences.lyricsShowRomanization, set: preferences.setLyricsRomanization },
    { id: "translation", label: "翻译", name: "translate" as const, enabled: preferences.lyricsShowTranslation, set: preferences.setLyricsTranslation },
  ];
  return <View testID="lyrics-display-controls" style={styles.controls}>
    {options.map(option => <Pressable key={option.id} testID={`lyrics-${option.id}-toggle`} accessibilityRole="switch"
      accessibilityLabel={option.label} accessibilityHint={`显示或隐藏歌词中已标记的${option.label}`}
      accessibilityState={{ checked: option.enabled }} onPress={() => option.set(!option.enabled)}
      style={({ pressed }) => [styles.button, option.enabled && styles.selected, { opacity: pressed ? .6 : 1 }]}>
      <LyricOptionIcon name={option.name} enabled={option.enabled} />
    </Pressable>)}
  </View>;
}

const styles = StyleSheet.create({
  controls: { flexDirection: "row", alignItems: "center", gap: 4, flexShrink: 0 },
  button: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: "rgba(255,255,255,.05)", borderColor: "rgba(255,255,255,.12)", borderWidth: 1 },
  selected: { backgroundColor: "rgba(255,255,255,.18)", borderColor: "rgba(255,255,255,.28)" },
  icon: { width: 26, height: 26, alignItems: "center", justifyContent: "center" },
});
