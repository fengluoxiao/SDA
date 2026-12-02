import React, { memo, useMemo } from "react";
import { Animated, Image, StyleSheet, Text, View } from "react-native";
import { IOSPlaybackSymbol } from "./IOSPlaybackSymbol";
import { formatPlaybackTime } from "./ios-ui-model";
import { PLAYER_PROGRESS_PAINT } from "./player-progress-paint";
import { MINI_MOTION_SAMPLES, miniMotionPose, progressMotionSegments, type MiniPlayerFrames } from "./mini-player-motion";

type MotionProps = { frames: MiniPlayerFrames; value: Animated.Value; active: boolean; motionId: number; positionMs: number; durationMs: number; home: boolean; targetColor: string; backgroundColor: string; stationaryProgress?: boolean };
const Stroke = memo(function Stroke({ frames, fraction, value, color }: { frames: MiniPlayerFrames; fraction: number; value: Animated.Value; color: string }) {
  const styles = useMemo(() => {
    const parts = progressMotionSegments(frames, fraction);
    return { segments: parts.map(part => ({ transform: [
      { translateX: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.x }) },
      { translateY: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.y }) },
      { rotate: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.angle }) },
      { scaleX: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.width }) },
      { scaleY: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.height }) },
    ] })), caps: parts.length ? [parts[0]!, parts[parts.length - 1]!].map((part, i) => ({ transform: [
      { translateX: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: i === 0 ? part.ax : part.bx }) },
      { translateY: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: i === 0 ? part.ay : part.by }) },
      { scale: value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: part.height }) },
    ] })) : [] };
  }, [frames, fraction, value]);
  return <View pointerEvents="none" style={StyleSheet.absoluteFill}>
    {styles.segments.map((style, i) => <Animated.View key={i} style={[s.segment, { backgroundColor: color }, style]} />)}
    {styles.caps.map((style, i) => <Animated.View key={"cap-" + i} style={[s.cap, { backgroundColor: color }, style]} />)}
  </View>;
});

// One persistent image is preloaded before hiding either real artwork view.
// Position and scale have separate containers and share the same measured center.
export const SharedMiniPlayerArtwork = memo(function SharedMiniPlayerArtwork({ frames, value, active, home, artworkUri, playing, fallbackArtwork, fallbackColor, onReady }: {
  frames: MiniPlayerFrames | null; value: Animated.Value; active: boolean; home: boolean; artworkUri: string; playing: boolean; fallbackArtwork: React.ReactNode; fallbackColor: string; onReady(uri: string): void;
}) {
  const styles = useMemo(() => {
    const geometry = frames ?? { artwork: { x: 0, y: 0, width: 1, height: 1 }, progress: { x: 0, y: 0, width: 1, height: 1 }, time: { x: 0, y: 0, width: 1, height: 1 }, mini: { x: 0, y: 0, width: 48, height: 54 } };
    const cover = geometry.artwork, poses = MINI_MOTION_SAMPLES.map(t => miniMotionPose(geometry, t));
    const sample = (read: (pose: ReturnType<typeof miniMotionPose>) => number) => value.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: poses.map(read) });
    return { position: { width: cover.width, height: cover.height, transform: [{ translateX: sample(p => p.center.x - cover.width / 2) }, { translateY: sample(p => p.center.y - cover.height / 2) }] },
      image: { left: 0, top: 0, width: cover.width, height: cover.height, borderRadius: sample(p => p.round * Math.min(cover.width, cover.height) / 2),
        transform: [{ scaleX: sample(p => p.width / cover.width) }, { scaleY: sample(p => p.height / cover.height) }] },
      shade: { opacity: sample(p => p.symbolOpacity * .3) },
      placeholder: { opacity: sample(p => 1 - p.symbolOpacity) },
      symbol: { left: cover.width / 2 - 8, top: cover.height / 2 - 8, opacity: sample(p => p.symbolOpacity) },
    };
  }, [frames, value]);
  return <View testID="shared-mini-player-artwork" pointerEvents="none" accessible={false} accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
    style={[StyleSheet.absoluteFill, { zIndex: home ? 0 : 30, opacity: active ? 1 : 0 }]}>
    <Animated.View style={[s.origin, styles.position]}>
      <Animated.View style={[s.artwork, styles.image]}>
        {!!artworkUri && !!frames && <Image key={artworkUri} source={{ uri: artworkUri }} onLoad={() => onReady(artworkUri)} resizeMode="contain" style={StyleSheet.absoluteFill} />}
        {artworkUri ? <Animated.View style={[StyleSheet.absoluteFill, { backgroundColor: "#000000" }, styles.shade]} /> : <Animated.View testID="shared-mini-player-placeholder" style={[StyleSheet.absoluteFill, { alignItems: "center", justifyContent: "center" }, styles.placeholder]}>{fallbackArtwork}</Animated.View>}
      </Animated.View>
      <Animated.View style={[s.symbol, styles.symbol]}><IOSPlaybackSymbol playing={playing} color={artworkUri ? "#ffffff" : fallbackColor} size={12} /></Animated.View>
    </Animated.View>
  </View>;
});

export const SharedMiniPlayerTransition = memo(function SharedMiniPlayerTransition(p: MotionProps) {
  // Prepare the progress graph while idle. Freeze the already attached graph
  // during transfer, so the tab gesture never has to allocate it or rebuild it.
  const preparedProgress = React.useRef({ time: formatPlaybackTime(p.positionMs), ratio: p.durationMs > 0 ? Math.max(0, Math.min(1, p.positionMs / p.durationMs)) : 0 });
  if (!p.active) preparedProgress.current = { time: formatPlaybackTime(p.positionMs), ratio: p.durationMs > 0 ? Math.max(0, Math.min(1, p.positionMs / p.durationMs)) : 0 };
  const progress = preparedProgress.current;
  const miniPosition = React.useRef(new Animated.Value(1)).current;
  const progressValue = p.stationaryProgress ? miniPosition : p.value;
  const styles = useMemo(() => {
    const from = p.frames.time, poses = MINI_MOTION_SAMPLES.map(t => miniMotionPose(p.frames, t));
    const sample = (read: (pose: ReturnType<typeof miniMotionPose>) => number) => progressValue.interpolate({ inputRange: MINI_MOTION_SAMPLES, outputRange: poses.map(read) });
    return { time: { width: from.width, height: from.height, transform: [{ translateX: sample(pose => pose.timeCenter.x - from.width / 2) },
      { translateY: sample(pose => pose.timeCenter.y - from.height / 2) }, { scale: sample(pose => pose.timeScale) }] } };
  }, [p.frames, progressValue]);
  const color = p.home ? PLAYER_PROGRESS_PAINT.fillColor : p.targetColor;
  React.useEffect(() => {
    if (__DEV__ && p.active) console.info("[SDA UI] landscape mini progress paint v2", { motion: p.motionId, home: p.home, stationary: !!p.stationaryProgress, track: p.home ? PLAYER_PROGRESS_PAINT.trackColor : p.targetColor, alpha: PLAYER_PROGRESS_PAINT.trackAlpha, iosGroupRaster: true });
  }, [p.motionId, p.active, p.home, p.stationaryProgress, p.targetColor]);
  // Keep native segments/interpolations attached at zero opacity between
  // gestures. Repeated transfers reuse them instead of remounting on tab press.
  return <View testID="shared-mini-player-transition" pointerEvents="none" accessible={false} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={[StyleSheet.absoluteFill, { zIndex: 30, opacity: p.active ? 1 : 0 }]}>
    <Animated.View testID="shared-mini-progress-layer" style={[StyleSheet.absoluteFill, { opacity: p.stationaryProgress ? p.value : 1 }]}>
      {/* Composite opaque segments once at the same alpha as the real slider.
          Preblending against a guessed solid background changes color over artwork. */}
      <View testID="shared-mini-track-paint" pointerEvents="none" collapsable={false} needsOffscreenAlphaCompositing shouldRasterizeIOS style={[StyleSheet.absoluteFill, { opacity: PLAYER_PROGRESS_PAINT.trackAlpha }]}>
        <Stroke frames={p.frames} fraction={1} value={progressValue} color={p.home ? PLAYER_PROGRESS_PAINT.trackColor : p.targetColor} />
      </View>
      <Stroke frames={p.frames} fraction={progress.ratio} value={progressValue} color={color} />
      <Animated.View style={[s.origin, styles.time]}><Text numberOfLines={1} style={{ color, fontSize: 11, lineHeight: p.frames.time.height, fontVariant: ["tabular-nums"], textAlign: "center" }}>{progress.time}</Text></Animated.View>
    </Animated.View>
  </View>;
});
const s = StyleSheet.create({
  origin: { position: "absolute", left: 0, top: 0 },
  artwork: { position: "absolute", overflow: "hidden" },
  symbol: { position: "absolute", width: 16, height: 16, alignItems: "center", justifyContent: "center" },
  segment: { position: "absolute", left: -.5, top: -.5, width: 1, height: 1 },
  cap: { position: "absolute", left: -.5, top: -.5, width: 1, height: 1, borderRadius: .5 },
});
