// Shared by the accepted portrait bar and the vertical native-bar trial.
export const iosTabAppearance = {
  tabBarBackgroundColor: "transparent",
  tabBarShadowColor: "transparent",
  tabBarBlurEffect: "systemDefault" as const,
};

const playbackItemState = { tabBarItemTitleFontColor: "#FFFFFF", tabBarItemIconColor: "#FFFFFF" };
export function iosPlaybackTabAppearance(accent: string) {
  const selected = { tabBarItemTitleFontColor: accent, tabBarItemIconColor: accent };
  const items = {
    normal: playbackItemState,
    selected,
    focused: selected,
    disabled: playbackItemState,
  };
  return {
    ...iosTabAppearance,
    stacked: items,
    inline: items,
    compactInline: items,
  };
}
