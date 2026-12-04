// Shared by the accepted portrait bar and the vertical native-bar trial.
export const iosTabAppearance = {
  tabBarBackgroundColor: "transparent",
  tabBarShadowColor: "transparent",
  tabBarBlurEffect: "systemDefault" as const,
};

const playbackItemState = { tabBarItemTitleFontColor: "#FFFFFF", tabBarItemIconColor: "#FFFFFF" };
const playbackItems = {
  normal: playbackItemState,
  selected: { tabBarItemTitleFontColor: "#FFFFFF" },
  focused: { tabBarItemTitleFontColor: "#FFFFFF" },
  disabled: playbackItemState,
};
export const iosPlaybackTabAppearance = {
  ...iosTabAppearance,
  stacked: playbackItems,
  inline: playbackItems,
  compactInline: playbackItems,
};
