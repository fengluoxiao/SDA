import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { build } from "esbuild";

const code = (await build({
  entryPoints: ["apps/mobile/src/NativeSettingsToggle.tsx"],
  bundle: true,
  platform: "node",
  format: "cjs",
  write: false,
  jsx: "automatic",
  external: [
    "react",
    "react/jsx-runtime",
    "react-native-worklets",
    "@expo/ui/swift-ui/modifiers",
    "./IOSSystemTabs",
  ],
})).outputFiles[0].text;

function loadHarness(syncAvailable = true, workletsAvailable = true) {
  let reactCursor = 0;
  let stateCursor = 0;
  let slots = [];
  let states = [];
  let pendingEffects = [];
  let rnQueue = [];

  const react = {
    __esModule: true,
    useRef(initial) {
      const index = reactCursor++;
      slots[index] ??= { current: initial };
      return slots[index];
    },
    useCallback(callback, dependencies) {
      const index = reactCursor++;
      const slot = slots[index];
      if (!slot || !slot.dependencies?.every((value, i) => Object.is(value, dependencies[i]))) {
        slots[index] = { callback, dependencies };
      }
      return slots[index].callback;
    },
    useEffect(effect, dependencies) {
      const index = reactCursor++;
      const slot = slots[index];
      if (!slot || !slot.dependencies?.every((value, i) => Object.is(value, dependencies[i]))) {
        const previous = slot?.cleanup;
        slots[index] = { dependencies, cleanup: previous };
        pendingEffects.push({ index, effect, previous });
      }
    },
  };
  const jsx = (type, props) => ({ type, props });
  const swiftUI = {
    Toggle: "Toggle",
    SyncToggle: "SyncToggle",
    useNativeState(initial) {
      const index = stateCursor++;
      if (!states[index]) {
        const writes = [];
        let value = initial;
        states[index] = {
          get value() { return value; },
          set value(next) { writes.push(next); value = next; },
          get() { return value; },
          set(next) { writes.push(next); value = next; },
          writes,
        };
      }
      return states[index];
    },
  };
  const previousExpo = globalThis.expo;
  globalThis.expo = {
    getViewConfig(module, view) {
      if (syncAvailable === "throw") throw new Error("native view unavailable");
      return syncAvailable && module === "ExpoUI" && view === "SyncToggleView" ? {} : null;
    },
  };
  const module = { exports: {} };
  try {
    new Function("require", "module", "exports", code)(name => {
      if (name === "react") return react;
      if (name === "react/jsx-runtime") return { jsx, jsxs: jsx, Fragment: "Fragment" };
      if (name === "./IOSSystemTabs") return { swiftUI };
      if (name === "@expo/ui/swift-ui/modifiers") return {
        disabled(value) { return { type: "disabled", value }; },
      };
      if (name === "react-native-worklets") {
        if (!workletsAvailable) throw new Error("native Worklets module unavailable");
        return {
          scheduleOnRN(callback, ...args) { rnQueue.push(() => callback(...args)); },
          scheduleOnUI(callback, ...args) { callback(...args); },
        };
      }
      throw new Error(`Unexpected wrapper dependency: ${name}`);
    }, module, module.exports);
  } finally {
    globalThis.expo = previousExpo;
  }

  const beginRender = () => {
    reactCursor = 0;
    stateCursor = 0;
    pendingEffects = [];
  };
  const commitEffects = () => {
    for (const { index, effect, previous } of pendingEffects) {
      previous?.();
      const cleanup = effect();
      slots[index].cleanup = cleanup;
    }
    pendingEffects = [];
  };
  const flushRN = () => {
    while (rnQueue.length) rnQueue.shift()();
  };

  function mount(initialProps) {
    let props = initialProps;
    let element;
    const render = nextProps => {
      props = nextProps;
      beginRender();
      const outer = module.exports.NativeSettingsToggle(props);
      if (outer.type === "Toggle") element = outer;
      else element = outer.type(props);
      commitEffects();
      return element;
    };
    render(props);
    return {
      get element() { return element; },
      get state() { return states[0]; },
      get desired() { return states[1]; },
      rerender(nextProps) { return render(nextProps); },
      tap(next) {
        assert.equal(element.type, "SyncToggle");
        element.props.isOn.value = next;
        element.props.onIsOnChangeSync(next);
      },
      flushRN,
      unmount() {
        for (const slot of slots) slot.cleanup?.();
        slots = [];
        states = [];
      },
    };
  }
  return { mount };
}

const tick = (ms = 10) => new Promise(resolve => setTimeout(resolve, ms));

test("native SyncToggle owns the visual state before the JS acknowledgement", () => {
  const harness = loadHarness();
  const calls = [];
  const toggle = harness.mount({
    label: "使用完全扩散场调音",
    isOn: false,
    onIsOnChange: value => { calls.push(value); },
  });
  assert.equal(toggle.element.type, "SyncToggle");
  assert.equal(toggle.state.value, false);
  assert.equal(toggle.desired.value, false);
  assert.deepEqual(toggle.state.writes, []);

  toggle.tap(true);
  assert.equal(toggle.state.value, true);
  assert.equal(toggle.desired.value, true);
  assert.deepEqual(calls, []);
  toggle.flushRN();
  assert.deepEqual(calls, [true]);
  const writesBeforeCanonicalAck = toggle.state.writes.length;

  toggle.rerender({
    label: "使用完全扩散场调音",
    isOn: true,
    onIsOnChange: value => { calls.push(value); },
  });
  assert.equal(toggle.state.writes.length, writesBeforeCanonicalAck);
  assert.deepEqual(calls, [true]);
  toggle.unmount();
});

test("accepted async updates stay native until React commits the canonical prop", async () => {
  const harness = loadHarness();
  const toggle = harness.mount({
    isOn: false,
    onIsOnChange: async () => true,
  });
  toggle.tap(true);
  toggle.flushRN();
  await tick();
  assert.equal(toggle.state.value, true);
  assert.equal(toggle.desired.value, true);
  assert.deepEqual(toggle.state.writes, [true]);

  toggle.rerender({ isOn: true, onIsOnChange: async () => true });
  assert.equal(toggle.state.value, true);
  assert.deepEqual(toggle.state.writes, [true]);
  toggle.unmount();
});

test("programmatic and dependent prop mirrors do not invoke user handlers", () => {
  const harness = loadHarness();
  const calls = [];
  const toggle = harness.mount({
    isOn: false,
    onIsOnChange: value => { calls.push(value); },
  });
  toggle.rerender({ isOn: true, onIsOnChange: value => { calls.push(value); } });
  assert.equal(toggle.desired.value, true);
  assert.equal(toggle.state.value, true);
  assert.deepEqual(toggle.state.writes, [true]);
  assert.deepEqual(toggle.desired.writes, [true]);

  toggle.element.props.onIsOnChangeSync(true);
  toggle.flushRN();
  assert.deepEqual(calls, []);

  toggle.rerender({ isOn: false, onIsOnChange: value => { calls.push(value); } });
  toggle.element.props.onIsOnChangeSync(false);
  toggle.flushRN();
  assert.equal(toggle.state.value, false);
  assert.deepEqual(calls, []);
  toggle.unmount();
});

test("rapid taps keep the newest native intent while stale async results settle", async () => {
  const harness = loadHarness();
  const calls = [];
  const results = [];
  const handler = value => new Promise(resolve => results.push({ value, resolve }));
  const toggle = harness.mount({ isOn: false, onIsOnChange: handler });

  toggle.tap(true);
  toggle.flushRN();
  toggle.tap(false);
  toggle.flushRN();
  toggle.tap(true);
  toggle.flushRN();
  assert.deepEqual(calls, []);
  assert.deepEqual(results.map(result => result.value), [true, false, true]);
  assert.equal(toggle.state.value, true);
  assert.equal(toggle.desired.value, true);

  results[0].resolve(false);
  results[1].resolve(true);
  await tick();
  assert.equal(toggle.state.value, true);
  toggle.rerender({ isOn: true, onIsOnChange: handler });
  results[2].resolve(true);
  await tick();
  assert.equal(toggle.state.value, true);
  assert.equal(toggle.desired.value, true);
  toggle.unmount();
});

test("rejected and no-op handlers roll native state back to the canonical prop", async () => {
  const harness = loadHarness();
  const toggle = harness.mount({
    isOn: false,
    onIsOnChange: async () => false,
  });
  toggle.tap(true);
  toggle.flushRN();
  await tick();
  assert.equal(toggle.state.value, false);
  assert.equal(toggle.desired.value, false);

  toggle.rerender({
    isOn: false,
    onIsOnChange: () => { throw new Error("native rejected"); },
  });
  toggle.tap(true);
  toggle.flushRN();
  assert.equal(toggle.state.value, false);
  assert.equal(toggle.desired.value, false);
  toggle.unmount();
});

test("disabled delivery is rejected before invoking the native command handler", () => {
  const harness = loadHarness();
  const calls = [];
  const toggle = harness.mount({
    isOn: false,
    disabled: true,
    onIsOnChange: value => { calls.push(value); },
  });
  toggle.tap(true);
  toggle.flushRN();
  assert.deepEqual(calls, []);
  assert.equal(toggle.state.value, false);
  assert.equal(toggle.desired.value, false);
  toggle.unmount();
});

test("older native binaries retain the controlled Toggle fallback without loading Worklets", () => {
  for (const capability of [false, "throw"]) {
    const harness = loadHarness(capability, false);
    const calls = [];
    const toggle = harness.mount({
      label: "动态封面",
      isOn: false,
      disabled: true,
      onIsOnChange: value => { calls.push(value); },
    });
    assert.equal(toggle.element.type, "Toggle");
    assert.equal(toggle.element.props.isOn, false);
    assert.deepEqual(toggle.element.props.modifiers, [{ type: "disabled", value: true }]);
    toggle.element.props.onIsOnChange(true);
    assert.deepEqual(calls, [true]);
  }
});

test("all iOS settings switches use the native-first wrapper and diffuse state is native-owned", () => {
  const settings = readFileSync("apps/mobile/src/IOSNativeSettings.tsx", "utf8");
  const headphone = readFileSync("apps/mobile/src/IOSHeadphoneDebugSettings.tsx", "utf8");
  assert.equal((settings.match(/<NativeSettingsToggle\b/g) ?? []).length, 19);
  assert.equal((headphone.match(/<NativeSettingsToggle\b/g) ?? []).length, 1);
  assert.doesNotMatch(settings, /<Toggle\b/);
  assert.doesNotMatch(headphone, /<Toggle\b/);

  const swiftModule = readFileSync("apps/mobile/modules/sda-core/ios/SdaModule.swift", "utf8");
  const swiftPlayer = readFileSync("apps/mobile/modules/sda-core/ios/SdaPlayer.swift", "utf8");
  assert.match(swiftModule, /AsyncFunction\("setDiffuseFieldTuning"\)/);
  assert.match(swiftModule, /AsyncFunction\("setPerSourceDiffuseField"\)/);
  assert.match(swiftPlayer, /func setDiffuseFieldTuning\(_ enabled: Bool\) throws -> String/);
  assert.match(swiftPlayer, /func setPerSourceDiffuseField\(_ enabled: Bool\) throws -> String/);
  assert.match(swiftPlayer, /profile\["perSourceDiffuseField"\]=\(profile\["diffuseFieldTuning"\] as\? Bool \?\? false\) && enabled/);
});
