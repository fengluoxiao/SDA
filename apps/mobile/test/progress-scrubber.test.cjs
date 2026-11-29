const assert = require("node:assert/strict");
const fs = require("node:fs");
const ts = require("typescript");
const { test } = require("node:test");
const compile = file => ts.transpileModule(fs.readFileSync(require("node:path").join(__dirname, "../src", file), "utf8"), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText;
const code = compile("use-progress-scrubber.ts"), sliderCode = compile("use-drag-slider.ts");

function player(overrides = {}, volume = false) {
  const cells = [], effects = [], seeks = [], changes = [], animations = [], listeners = new Set();
  let cursor = 0, options = { sourceKey: "song-a", durationMs: 120000, positionMs: 10000, identity: "volume", value: .5, disabled: false, seekTo: ms => seeks.push(ms), onChange: v => changes.push(v), ...overrides };
  const changed = (a, b) => !a || a.some((value, i) => value !== b[i]);
  const hooks = {
    useRef(value) { const i = cursor++; return cells[i] ??= { current: value }; },
    useState(value) { const i = cursor++; cells[i] ??= { value }; return [cells[i].value, v => { cells[i].value = v; }]; },
    useMemo(fn, deps) { const i = cursor++; if (!cells[i] || changed(cells[i].deps, deps)) cells[i] = { value: fn(), deps }; return cells[i].value; },
    useEffect(fn, deps) { const i = cursor++; if (!cells[i] || changed(cells[i].deps, deps)) { const old = cells[i]; cells[i] = { deps }; effects.push(() => { old?.cleanup?.(); cells[i].cleanup = fn(); }); } },
  };
  const native = {
    Animated: { Value: class { stopAnimation() {} }, spring(_value, settings) { return { start() { animations.push(settings.toValue); } }; } },
    PanResponder: { create: handlers => ({ panHandlers: handlers }) },
    AppState: { addEventListener(_name, callback) { listeners.add(callback); return { remove() { listeners.delete(callback); } }; } },
  };
  const slider = { exports: {} };
  new Function("require", "module", "exports", sliderCode)(name => name === "react" ? hooks : native, slider, slider.exports);
  const module = { exports: {} };
  new Function("require", "module", "exports", code)(() => slider.exports, module, module.exports);
  let view;
  const hook = volume ? slider.exports.useDragSlider : module.exports.useProgressScrubber;
  const render = (patch = {}) => { options = { ...options, ...patch }; cursor = 0; view = hook(options); while (effects.length) effects.shift()(); cursor = 0; view = hook(options); return view; };
  render();
  const event = x => ({ nativeEvent: { locationX: x } });
  const state = (dx = 0, numberActiveTouches = 1, dy = 0) => ({ dx, dy, numberActiveTouches });
  return {
    seeks, changes, animations, render,
    layout(width) { view.onLayout({ nativeEvent: { layout: { width } } }); return render(); },
    grant(x, touches = 1) { view.panHandlers.onPanResponderGrant(event(x), state(0, touches)); return render(); },
    move(dx, touches = 1, dy = 0) { view.panHandlers.onPanResponderMove(event(9999), state(dx, touches, dy)); return render(); },
    release(dx = 0) { view.panHandlers.onPanResponderRelease(event(9999), state(dx, 0)); return render(); },
    cancel() { view.panHandlers.onPanResponderTerminate(); return render(); },
    background() { for (const listener of listeners) listener("background"); return render(); },
    unmount() { for (const cell of cells) cell?.cleanup?.(); },
  };
}

test("hold keeps the current time, relative drag follows finger, release submits once", () => {
  const p = player(); p.layout(300);
  assert.equal(p.grant(75).positionMs, 10000);
  assert.equal(p.render({ positionMs: 14000 }).positionMs, 10000, "playback polling cannot overwrite held preview");
  assert.equal(p.move(75).positionMs, 40000);
  assert.deepEqual(p.seeks, []);
  assert.equal(p.animations.at(-1), 1.8);
  assert.equal(p.release(90).isScrubbing, false);
  assert.deepEqual(p.seeks, [46000]);
  assert.equal(p.animations.at(-1), 1);
  p.release(90); assert.deepEqual(p.seeks, [46000]);
});
test("taps anywhere, stationary holds, tiny jitter and vertical slips never seek", () => {
  for (const x of [0, 1, 150, 299, 300]) {
    const p = player(); p.layout(300); assert.equal(p.grant(x).positionMs, 10000);
    p.move(4); p.release(4); assert.deepEqual(p.seeks, []); assert.equal(p.animations.at(-1), 1);
  }
  const p = player(); p.layout(300); p.grant(150); p.move(10, 1, 80); p.cancel(); assert.deepEqual(p.seeks, []);
});
test("dragging outside clamps both ends and avoids seeking past EOF", () => {
  const p = player(); p.layout(300); p.grant(150); assert.equal(p.move(-500).positionMs, 0); p.release(-500);
  p.grant(150); assert.equal(p.move(500).positionMs, 119999); p.release(500); assert.deepEqual(p.seeks, [0, 119999]);
});
test("normal playback ticks and changing callback do not recreate the responder", () => {
  const p = player(); const first = p.layout(300).panHandlers; p.grant(75);
  const calls = []; const next = p.render({ positionMs: 22000, seekTo: ms => calls.push(ms) });
  assert.equal(next.panHandlers, first); p.move(75); p.release(75); assert.deepEqual(calls, [40000]); assert.deepEqual(p.seeks, []);
});
test("changing song while dragging cancels and cannot seek the new song", () => {
  const p = player(); p.layout(300); p.grant(75); assert.equal(p.render({ sourceKey: "song-b" }).isScrubbing, false); p.release(50); assert.deepEqual(p.seeks, []);
});
test("duration change, preparation and layout rotation cancel safely", () => {
  for (const action of [p => p.render({ durationMs: 60000 }), p => p.render({ disabled: true }), p => p.layout(600)]) {
    const p = player(); p.layout(300); p.grant(75); assert.equal(action(p).isScrubbing, false); p.release(50); assert.deepEqual(p.seeks, []);
  }
});
test("multitouch and OS gesture cancellation never seek", () => {
  for (const action of [p => p.move(10, 2), p => p.cancel(), p => p.background()]) {
    const p = player(); p.layout(300); p.grant(75); action(p); p.release(50); assert.deepEqual(p.seeks, []);
  }
});
test("unknown duration, missing source, disabled state and invalid geometry cannot seek", () => {
  for (const options of [{ durationMs: 0 }, { durationMs: NaN }, { sourceKey: "" }, { disabled: true }, { seekTo: undefined }]) {
    const p = player(options); p.layout(300); p.grant(75); p.release(); assert.deepEqual(p.seeks, []);
  }
  for (const width of [0, NaN]) { const p = player(); p.layout(width); p.grant(75); p.release(); assert.deepEqual(p.seeks, []); }
});
test("unmounting during a hold cannot submit a seek", () => {
  const p = player(); p.layout(300); p.grant(75); p.unmount(); p.release(); assert.deepEqual(p.seeks, []);
});

test("both player layouts bind the shared gesture, preview and noninteractive fill", () => {
  for (const file of ["IOSPlayer.tsx", "RemotePlayer.tsx"]) {
    const source = fs.readFileSync(require("node:path").join(__dirname, "../src", file), "utf8");
    assert.match(source, /useProgressScrubber\(/);
    assert.match(source, /\{\.\.\.progressGesture\.panHandlers\}/);
    assert.match(source, /time\(progressGesture\.positionMs\)/);
    assert.match(source, /pointerEvents="none" style=\{(?:\[np\.fill|\{ height: 5)/);
    assert.doesNotMatch(source, /onTouchEnd=|progressStart|progressWidth/);
  }
});

test("touch origin never causes a jump, and a drag stays captured outside the rail", () => {
  for (const x of [0, 299]) {
    const p = player(); const view = p.layout(300); p.grant(x);
    assert.equal(view.panHandlers.onPanResponderTerminationRequest(), false);
    assert.equal(view.panHandlers.onShouldBlockNativeResponder(), true);
    assert.equal(p.move(30).positionMs, 22000);
    p.move(40, 1, 100); p.release(40); assert.deepEqual(p.seeks, [26000]);
  }
});

test("volume taps and holds enlarge the bar without a volume write", () => {
  const p = player({}, true); p.layout(300);
  for (const x of [0, 150, 300]) { assert.equal(p.grant(x).value, .5); p.move(2); p.release(2); }
  assert.deepEqual(p.changes, []);
  assert.deepEqual(p.seeks, []);
});

test("volume follows horizontal distance continuously and never snaps to the touch", () => {
  const p = player({}, true); p.layout(300); p.grant(290);
  assert.equal(p.move(30).value, .6);
  assert.equal(p.render({ value: .55 }).value, .6, "hardware feedback cannot reset the drag origin");
  assert.equal(p.move(60).value, .7); p.release(60);
  assert.deepEqual(p.changes, [.6, .7], "release must not write the same volume twice");
});

test("volume cancellation, rotation and background discard stale touches", () => {
  for (const action of [p => p.cancel(), p => p.layout(600), p => p.background(), p => p.move(50, 2)]) {
    const p = player({}, true); p.layout(300); p.grant(290); p.move(30); action(p); p.release(100);
    assert.deepEqual(p.changes, [.6]); assert.equal(p.animations.at(-1), 1);
  }
});
