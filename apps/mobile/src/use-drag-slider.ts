import { useEffect, useMemo, useRef, useState } from "react";
import { Animated, AppState, PanResponder, type LayoutChangeEvent } from "react-native";

type Options = {
  identity: string;
  value: number;
  disabled?: boolean;
  onChange?(value: number): void;
  onCommit?(value: number): void;
};
const clamp = (value: number) => Math.max(0, Math.min(1, value));

/** Touch down enlarges the paint only. Horizontal dragging adjusts from the
 * current value, never from the location where the finger happened to land. */
export function useDragSlider(options: Options) {
  const latest = useRef(options); latest.current = options;
  const width = useRef(0);
  const drag = useRef<{ identity: string; start: number; value: number; moved: boolean } | null>(null);
  const [preview, setPreview] = useState<{ identity: string; value: number } | null>(null);
  const scale = useRef(new Animated.Value(1)).current;
  const gesture = useMemo(() => {
    const enabled = () => !latest.current.disabled && Number.isFinite(latest.current.value) && width.current > 0;
    const animate = (active: boolean) => {
      scale.stopAnimation();
      Animated.spring(scale, { toValue: active ? 1.8 : 1, damping: 26, stiffness: 340, mass: 1, overshootClamping: true, useNativeDriver: true }).start();
    };
    const cancel = () => { drag.current = null; setPreview(null); animate(false); };
    const valid = () => enabled() && drag.current?.identity === latest.current.identity;
    const move = (dx: number, dy: number) => {
      const current = drag.current;
      if (!valid() || !current || !Number.isFinite(dx) || !Number.isFinite(dy)) { cancel(); return; }
      if (!current.moved && (Math.abs(dx) < 6 || Math.abs(dx) <= Math.abs(dy))) return;
      current.moved = true;
      const value = clamp(current.start + dx / width.current);
      if (value === current.value) return;
      current.value = value;
      setPreview({ identity: current.identity, value });
      latest.current.onChange?.(value);
    };
    const responder = PanResponder.create({
      onStartShouldSetPanResponder: enabled,
      onStartShouldSetPanResponderCapture: enabled,
      onShouldBlockNativeResponder: () => true,
      onPanResponderTerminationRequest: () => false,
      onPanResponderGrant: (_event, state) => {
        if (!enabled() || state.numberActiveTouches !== 1) { cancel(); return; }
        const p = latest.current, value = clamp(p.value);
        drag.current = { identity: p.identity, start: value, value, moved: false };
        setPreview({ identity: p.identity, value }); animate(true);
      },
      onPanResponderMove: (_event, state) => {
        if (state.numberActiveTouches !== 1) { cancel(); return; }
        move(state.dx, state.dy);
      },
      onPanResponderRelease: (_event, state) => {
        if (state.numberActiveTouches > 0) { cancel(); return; }
        move(state.dx, state.dy);
        const current = valid() ? drag.current : null;
        cancel();
        if (current?.moved) latest.current.onCommit?.(current.value);
      },
      onPanResponderTerminate: cancel,
    });
    return { ...responder, cancel };
  }, [scale]);
  useEffect(() => { gesture.cancel(); }, [options.identity, options.disabled, gesture]);
  useEffect(() => {
    const subscription = AppState.addEventListener("change", state => { if (state !== "active") gesture.cancel(); });
    return () => { subscription.remove(); drag.current = null; scale.stopAnimation(); };
  }, [gesture, scale]);
  const onLayout = (event: LayoutChangeEvent) => {
    const next = event.nativeEvent.layout.width;
    if (width.current !== next && drag.current) gesture.cancel();
    width.current = Number.isFinite(next) ? Math.max(0, next) : 0;
  };
  const tracking = preview !== null && preview.identity === options.identity && !options.disabled;
  return { panHandlers: gesture.panHandlers, onLayout, scale, tracking, value: tracking ? preview.value : clamp(options.value) };
}
