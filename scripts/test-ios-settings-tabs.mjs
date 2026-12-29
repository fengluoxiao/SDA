import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "esbuild";

const source = readFileSync("apps/mobile/src/IOSNativeSettings.tsx", "utf8");
const categories = ["device", "playback", "sound", "interface", "system"];
const sections = {
  device: [],
  playback: ["播放操作", "歌词", "封面", "播放"],
  sound: ["杜比全景声", "声音增强", "360RA／Audio Vivid", "ALAC 立体声", "空间渲染", "空间线索强度"],
  interface: ["界面布局", "界面", "空间视图", "主题色"],
  system: ["应用与输出"],
};

function categorySource(id) {
  const blocks = [];
  const marker = `{category === "${id}" && <>`;
  let offset = 0;
  while ((offset = source.indexOf(marker, offset)) !== -1) {
    const start = offset + marker.length;
    const end = source.indexOf("</>}", start);
    assert.notEqual(end, -1, `unterminated settings category ${id}`);
    blocks.push(source.slice(start, end));
    offset = end + 3;
  }
  return blocks.join("\n");
}

for (const id of categories) {
  const body = categorySource(id);
  const actualTitles = [...body.matchAll(/<Section title="([^"]+)"/g)].map(match => match[1]);
  assert.deepEqual(actualTitles, sections[id], `${id} must contain exactly its expected sections`);
  assert.equal(body.includes("<IOSOutputDeviceSettings"), id === "device", "output device settings must only appear in device");
  assert.equal(body.includes("<RemoteDiagnosticsSettings"), id === "system", "remote diagnostics must only appear in system");
}
assert.doesNotMatch(source, /播放模式|setPlaybackMode/);

const result = await build({
  entryPoints: ["apps/mobile/src/IOSNativeSettings.tsx"],
  bundle: true,
  platform: "node",
  format: "cjs",
  write: false,
  external: [
    "react",
    "react-native",
    "react-native-screens",
    "./IOSSystemTabs",
    "expo-document-picker",
    "./IOSNativePage",
    "./app-theme",
    "./navigation-preferences",
    "@expo/ui/swift-ui/modifiers",
  ],
});

const react = {
  createElement: (type, props, ...children) => ({ type, props: { ...props, children: children.flat(Infinity) } }),
  useState(initial) {
    return [initial, () => {}];
  },
  useRef: current => ({ current }),
};
const TabView = Object.assign(function TabView() {}, { Tab: "TabView.Tab" });
const swiftUI = { Host: "Host", TabView };
globalThis.expo = { getViewConfig: () => ({}) };
const mockRequire = name => {
  if (name === "react") return react;
  if (name === "react-native") return {
    Platform: { OS: "ios", Version: 26, isPad: false },
    StyleSheet: { absoluteFill: {} },
    PlatformColor: value => value,
    useWindowDimensions: () => ({ width: 390, height: 844 }),
    View: "View",
    Modal: "Modal",
  };
  if (name === "./IOSSystemTabs") return { swiftUI };
  if (name === "./IOSNativePage") return { IOSNativePage: "NativePage", hasNativePageHeader: true };
  if (name === "react-native-screens") return {
    ScreenStack: "ScreenStack",
    ScreenStackItem: "ScreenStackItem",
    ScreenStackHeaderLeftView: "ScreenStackHeaderLeftView",
    ScreenStackHeaderRightView: "ScreenStackHeaderRightView",
  };
  if (name === "./app-theme") return {
    useAppTheme: () => ({ id: "sakiko", accent: "#7799CC", setTheme() {} }),
    CHARACTER_THEMES: [],
    validTheme: () => true,
  };
  if (name === "./navigation-preferences") return {
    useNavigationPreferences: () => ({ onlineLyricsEnabled: true }),
  };
  if (name === "expo-document-picker") return { getDocumentAsync: async () => ({ canceled: true }) };
  if (name === "@expo/ui/swift-ui/modifiers") return new Proxy({}, {
    get: (_, key) => (...args) => ({ name: key, args }),
  });
  throw new Error(`Unexpected settings tab test dependency: ${name}`);
};

const module = { exports: {} };
new Function("require", "module", "exports", "__DEV__", result.outputFiles[0].text)(
  mockRequire, module, module.exports, false,
);

const navigation = module.exports.IOSSettingsNavigation({
  children: "home",
  settings: true,
  onSettingsChange() {},
  title: "正在播放",
  player: {},
  accent: "#7799CC",
  theme: "light",
});
const settingsScreen = navigation.props.children[1];
const nativePage = settingsScreen.props.children[0];
const host = nativePage.props.children[0];
const tabsElement = host.props.children[0];
assert.equal(tabsElement.type.name, "NativeSettingsForm");
const tabView = tabsElement.type(tabsElement.props);

assert.equal(tabView.type.name, "TabView");
assert.equal(tabView.props.defaultSelection, "device");
assert.equal(tabView.props.selection, undefined);
assert.equal(tabView.props.onSelectionChange, undefined);
assert.equal(tabView.props.modifiers[0].name, "tabViewStyle");
assert.deepEqual(tabView.props.modifiers[0].args[0], { type: "automatic" });
assert.equal(tabView.props.modifiers[1].name, "tint");
assert.equal(tabView.props.modifiers[1].args[0], "#7799CC");
assert.equal(tabView.props.modifiers[2].name, "background");
assert.deepEqual(tabView.props.modifiers[2].args, ["systemGroupedBackground", { ignoresSafeAreaEdges: "all" }]);
assert.deepEqual(tabView.props.children.map(tab => tab.type), categories.map(() => "TabView.Tab"));
assert.deepEqual(tabView.props.children.map(tab => tab.props.label), ["设备", "播放", "声音", "界面", "系统"]);
assert.deepEqual(tabView.props.children.map(tab => tab.props.systemImage), ["headphones", "play.circle", "waveform", "rectangle.3.group", "gearshape"]);
assert.deepEqual(tabView.props.children.map(tab => tab.props.value), categories);
assert.deepEqual(tabView.props.children.map(tab => tab.props.children[0].props.category), categories);

console.log("iOS settings bottom tabs: five native categories, native-owned selection and complete section grouping passed.");
