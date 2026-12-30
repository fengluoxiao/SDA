"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const os = require("node:os");
const https = require("node:https");
const { createHeadphoneEditor, requestPinned, endpoint } = require("../sdaheadphone-editor.cjs");
const tool = process.env.SDA_HEADPHONE_TOOL || path.join(__dirname, "../native-renderer", process.platform === "win32" ? "sdaheadphone.exe" : "sdaheadphone");
const source = path.resolve(__dirname, "../../native-renderer/assets/sony-wh1000xm5/profile-document.json");
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
async function temporary(t) {
  const parent = await fs.realpath(os.tmpdir()), root = await fs.mkdtemp(path.join(parent, "sda-headphone-editor-"));
  t.after(async () => { const real = await fs.realpath(root); assert.ok(real.startsWith(parent + path.sep) && path.basename(real).startsWith("sda-headphone-editor-")); await fs.rm(real, { recursive: true, force: true }); });
  return root;
}
test("native authoring, file export/import and corrupted files", async t => {
  await fs.access(tool); const root = await temporary(t), saved = path.join(root, "MyHeadphone.sdaheadphone"); let opened = saved, applied = null;
  const editor = createHeadphoneEditor({ root: () => path.join(root, "work"), executable: () => tool, parent: () => null,
    dialog: { showOpenDialog: async () => ({ canceled: false, filePaths: [opened] }), showSaveDialog: async () => ({ canceled: false, filePath: saved }) }, nativeApply: async file => { applied = file; return true; } });
  t.after(() => editor.close());
  const document = JSON.parse(await fs.readFile(source, "utf8")); document.profileId = (await editor.operation({ op: "new" })).profileId;
  document.meta.name = "自定义 🎧 耳机";
  const built = await editor.operation({ op: "validate", document }); assert.equal(built.document.meta.name, document.meta.name); assert.ok(built.summary.maximumResponseDb <= .01);
  const exported = await editor.operation({ op: "save", document }); const bytes = await fs.readFile(saved);
  assert.equal(bytes.subarray(0, 8).toString("ascii"), "SDAHPF\r\n"); assert.ok(!bytes.includes(Buffer.from("private-device")));
  const imported = await editor.operation({ op: "import" }); assert.equal(imported.summary.id, exported.summary.id); assert.deepEqual(imported.document.bands, document.bands);
  await editor.operation({ op: "apply", document }); assert.ok(applied.endsWith(".sdaheadphone")); await editor.operation({ op: "bypass" }); assert.equal(applied, null);
  bytes[200] ^= 1; opened = path.join(root, "Corrupt.sdaheadphone"); await fs.writeFile(opened, bytes);
  await assert.rejects(editor.operation({ op: "import" }), /digest_mismatch/);
  document.bands[0].q = 0; await assert.rejects(editor.operation({ op: "validate", document }), /invalid_dsp/);
});
test("native editor preserves per-ear v1.3 FIR and rejects invalid FIR", async t => {
  await fs.access(tool); const root = await temporary(t), saved = path.join(root, "Fir.sdaheadphone"); let opened = saved;
  const editor = createHeadphoneEditor({ root: () => path.join(root, "work"), executable: () => tool, parent: () => null,
    dialog: { showOpenDialog: async () => ({ canceled: false, filePaths: [opened] }), showSaveDialog: async () => ({ canceled: false, filePath: saved }) }, nativeApply: async () => true });
  t.after(() => editor.close());
  const document = JSON.parse(await fs.readFile(source, "utf8")); document.profileId = (await editor.operation({ op: "new" })).profileId;
  document.preampDb = null; document.bands = [];
  document.hptf = { left: { bands: [], gainDb: 0, delaySamples: 0, inverted: false, firCoefficients: [0, 0.25, 0.75, 0] },
    right: { bands: [], gainDb: 0, delaySamples: 0, inverted: false, firCoefficients: [0.5, -0.5] } };
  const built = await editor.operation({ op: "validate", document });
  assert.deepEqual(built.document.hptf.left.firCoefficients, document.hptf.left.firCoefficients);
  assert.deepEqual(built.document.hptf.right.firCoefficients, document.hptf.right.firCoefficients);
  const exported = await editor.operation({ op: "save", document }); const bytes = await fs.readFile(saved);
  assert.equal(bytes.readUInt16LE(10), 3); assert.equal(exported.summary.id, built.summary.id);
  const imported = await editor.operation({ op: "import" }); assert.deepEqual(imported.document.hptf, document.hptf);
  const maxFir = Array(1024).fill(0); maxFir[0] = 1; document.hptf.left.firCoefficients = maxFir;
  const maximum = await editor.operation({ op: "validate", document });
  assert.deepEqual(maximum.document.hptf.left.firCoefficients, maxFir);
  document.hptf.left.firCoefficients = Array(1025).fill(0); await assert.rejects(editor.operation({ op: "validate", document }), /array too large|HPTF/);
  document.hptf.left.firCoefficients = [65]; await assert.rejects(editor.operation({ op: "validate", document }), /HPTF/);
});
test("pinned TLS refuses the wrong certificate before sending a token", async t => {
  const certificate = require("../remote-certificate.cjs").createRemoteCertificate(); let requests = 0;
  const server = https.createServer(certificate, (request, response) => { requests++; assert.equal(request.headers.authorization, "Bearer synthetic-token"); response.end(JSON.stringify({ ok: true })); });
  server.on("tlsClientError", () => {}); await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => server.close(resolve)));
  const target = { host: "127.0.0.1", port: server.address().port, fingerprint: certificate.fingerprint };
  assert.deepEqual(await requestPinned(target, "/", undefined, "synthetic-token"), { ok: true }); assert.equal(requests, 1);
  await assert.rejects(requestPinned({ ...target, fingerprint: "0".repeat(64) }, "/", undefined, "synthetic-token"), /指纹/);
  assert.equal(requests, 1); assert.throws(() => endpoint("https://example.com")); assert.deepEqual(endpoint("[::1]:45873"), { host: "::1", port: 45873 });
});
test("native phone TLS preview, A/B, commit and disconnect", { skip: !process.env.SDA_HEADPHONE_DEBUG_READY }, async t => {
  const root = await temporary(t), ready = process.env.SDA_HEADPHONE_DEBUG_READY;
  let connection; const deadline = Date.now() + 10000;
  while (!connection) { try { connection = JSON.parse(await fs.readFile(ready, "utf8")); } catch { assert.ok(Date.now() < deadline, "native probe did not start"); await delay(50); } }
  const editor = createHeadphoneEditor({ root: () => root, executable: () => tool, parent: () => null, dialog: {}, nativeApply: async () => true });
  t.after(async () => { await editor.close(); await fs.writeFile(ready.replace(/\.[^.]+$/, ".stop"), "done"); });
  await assert.rejects(editor.operation({ op: "connect", endpoint: `127.0.0.1:${connection.port}`, fingerprint: "0".repeat(64), code: connection.code }), /指纹/);
  await editor.operation({ op: "connect", endpoint: `127.0.0.1:${connection.port}`, fingerprint: connection.fingerprint, code: connection.code });
  let paired; for (let i = 0; i < 30; i++) { paired = await editor.operation({ op: "pollPair" }); if (paired.connected) break; await delay(50); }
  assert.ok(paired.connected); assert.equal(paired.snapshot.nativeBackend, true); assert.equal(paired.snapshot.baseline, "reference");
  const document = JSON.parse(await fs.readFile(source, "utf8")); document.profileId = (await editor.operation({ op: "new" })).profileId; document.meta.name = "Loopback imported headphone";
  async function applied(sequence) { const deadline = Date.now() + 5000; while (true) { const state = (await editor.operation({ op: "snapshot" })).snapshot;
    if (state.activeSequence === sequence) return state; assert.ok(Date.now() < deadline, "native render worker did not apply profile"); await delay(50); } }
  document.monitor = { enabled: true, levelDb: -6, dim: false, dimDb: -20, muted: false, bassEnabled: false, crossoverHz: 80, bassDb: 0, outputs: {}, hardware: { enabled: true, inputDb: 0, dacBits: 24, lineRms: 2, gainDb: 26, railV: 28, currentA: 7, loadOhms: 8, outputOhms: .05, bandwidthHz: 60000 } };
  const preview = await editor.operation({ op: "preview", document }); const audible = await applied(preview.remote.acceptedSequence);
  assert.equal(audible.nativeMonitorEnabled, true); assert.equal(audible.nativeHardwareEnabled, true);
  const original = await editor.operation({ op: "compare", selection: "baseline" }); const baseline = await applied(original.acceptedSequence);
  assert.equal(baseline.nativeMonitorEnabled, false); assert.equal(baseline.nativeHardwareEnabled, false);
  const candidate = await editor.operation({ op: "compare", selection: "preview" }); await applied(candidate.acceptedSequence);
  const commit = await editor.operation({ op: "commit", document }); const state = await applied(commit.remote.acceptedSequence);
  assert.equal(state.baseline, commit.summary.id); assert.equal(state.preview, false);
  await editor.operation({ op: "disconnect" });
});
