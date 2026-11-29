import { useDragSlider } from "./use-drag-slider";

type Options = {
  sourceKey: string;
  durationMs: number;
  positionMs: number;
  disabled: boolean;
  seekTo?: (positionMs: number) => void;
};

// A hold only previews the current time. Submit one native seek after a drag.
export function useProgressScrubber(options: Options) {
  const enabled = !options.disabled && !!options.sourceKey && !!options.seekTo && Number.isFinite(options.durationMs) && options.durationMs > 0;
  const slider = useDragSlider({
    identity: JSON.stringify([options.sourceKey, options.durationMs]),
    value: Number.isFinite(options.durationMs) && options.durationMs > 0 ? options.positionMs / options.durationMs : 0,
    disabled: !enabled,
    onCommit: value => options.seekTo?.(Math.min(options.durationMs - 1, value * options.durationMs)),
  });
  return { panHandlers: slider.panHandlers, onLayout: slider.onLayout, scale: slider.scale, isScrubbing: slider.tracking,
    positionMs: slider.tracking ? Math.min(options.durationMs - 1, slider.value * options.durationMs) : options.positionMs,
    progress: slider.value };
}
