import React from "react";
import { Animated, View } from "react-native";
import { hasSystemVolumeSlider, SystemVolumeSlider } from "./SystemVolumeSlider";
import { useDragSlider } from "./use-drag-slider";

type Props = { value: number; activeColor: string; inactiveColor: string; onChange(value: number): void; onTracking?(active: boolean): void };
export function PlayerVolumeSlider(props: Props) {
  return hasSystemVolumeSlider ? <SystemVolumeSlider {...props} /> : <PreviewVolumeSlider {...props} />;
}

function PreviewVolumeSlider({ value, activeColor, inactiveColor, onChange, onTracking }: Props) {
  const slider = useDragSlider({ identity: "volume", value, onChange });
  const trackingCallback = React.useRef(onTracking); trackingCallback.current = onTracking;
  React.useEffect(() => { trackingCallback.current?.(slider.tracking); return () => { if (slider.tracking) trackingCallback.current?.(false); }; }, [slider.tracking]);
  return <View testID="player-volume-touch" {...slider.panHandlers} onLayout={slider.onLayout}
    accessible accessibilityRole="adjustable" accessibilityLabel="音量，左右滑动调整" accessibilityHint="点击只放大音量条，不改变音量"
    accessibilityValue={{ min: 0, max: 100, now: Math.round(slider.value * 100) }}
    accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
    onAccessibilityAction={event => onChange(Math.max(0, Math.min(1, value + (event.nativeEvent.actionName === "increment" ? .05 : -.05))))}
    style={{ flex: 1, height: 44, justifyContent: "center" }}>
    <Animated.View pointerEvents="none" style={{ height: 5, borderRadius: 4, overflow: "hidden", backgroundColor: inactiveColor, transform: [{ scaleY: slider.scale }] }}>
      <View style={{ height: 5, borderRadius: 4, backgroundColor: activeColor, width: `${slider.value * 100}%` }} />
    </Animated.View>
  </View>;
}
