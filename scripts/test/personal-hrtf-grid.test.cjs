const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const zlib = require("node:zlib");
const { pathToFileURL } = require("node:url");

const grid = require("../../apps/desktop/personal-hrtf-grid.cjs");
const library = require("../../apps/desktop/personal-hrtf-library.cjs");
const { importInWorker } = require("../../apps/desktop/personal-hrtf.cjs");

function regularPositions(azimuthSteps = 16, elevationSteps = 3, offset = 0) {
  const positions = [{ azimuth: offset, elevation: -90 }];
  for (let ring = 1; ring < elevationSteps; ring++) {
    for (let azimuth = 0; azimuth < azimuthSteps; azimuth++) {
      positions.push({
        azimuth: offset + azimuth * 360 / azimuthSteps,
        elevation: -90 + ring * 180 / elevationSteps,
      });
    }
  }
  positions.push({ azimuth: offset, elevation: 90 });
  return positions;
}

async function main() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sda-hrtf-grid-"));
  const previousHelper = process.env.SDA_DIFFUSE_FIELD_HELPER;
  const helper = path.join(root, "diffuse-helper.cjs");
  fs.writeFileSync(helper, `const fs=require('node:fs');
const canonical=value=>Array.isArray(value)?value.map(canonical):value&&typeof value==='object'?Object.fromEntries(Object.keys(value).sort().map(key=>[key,canonical(value[key])])):value;
const manifestPath=process.argv[2];
const manifest=JSON.parse(fs.readFileSync(manifestPath,'utf8'));
manifest.processing=manifest.processing||{};
manifest.processing.diffuseField=manifest.processing.diffuseField||{state:'unverified',preparation:'none',perEar:true};
manifest.processing.diffuseField.preparation='sda-hdf-dtf-v1';
manifest.processing.diffuseField.method='sda-hdf-dtf-v1';
manifest.processing.diffuseFieldFilter={schemaVersion:1,method:'sda-hdf-dtf-v1',sampleRate:48000,taps:257,left:[1],right:[1]};
fs.writeFileSync(manifestPath,JSON.stringify(canonical(manifest),null,2));
`);
  process.env.SDA_DIFFUSE_FIELD_HELPER = helper;
  try {
    const positions = regularPositions();
    const support = grid.generateSupport(positions);
    assert(support);
    assert.equal(support.method, "regular-lat-long-grid-v1");
    assert.equal(support.azimuthSteps, 16);
    assert.equal(support.elevationSteps, 3);
    assert.equal(support.vertices, 34);
    assert.equal(support.faces, 64);
    assert.equal(support.data.positions.length, 34);
    assert.equal(support.data.faces.length, 64);
    assert.deepEqual(
      grid.validateSupport(support.bytes, positions),
      { azimuthSteps: 16, elevationSteps: 3, rings: 2, vertices: 34, faces: 64 },
    );
    assert.equal(grid.sha256(support.bytes), support.sha256);
    assert.deepEqual(grid.direction({ azimuth: 90, elevation: 0 }), [-1, Math.cos(Math.PI / 2), 0]);
    assert.deepEqual(grid.direction({ azimuth: -90, elevation: 0 }).slice(0, 2), [1, Math.cos(Math.PI / 2)]);
    assert.deepEqual(grid.generateSupport(positions), support, "support generation must be deterministic");

    const shifted = regularPositions(16, 3, 11.25);
    assert.deepEqual(grid.regularGrid(shifted), { azimuthSteps: 16, elevationSteps: 3, rings: 2 });
    const shiftedSupport = grid.generateSupport(shifted);
    assert(shiftedSupport);
    assert.notEqual(shiftedSupport.sha256, support.sha256);
    grid.validateSupport(shiftedSupport.bytes, shifted);

    const asymmetric = regularPositions(16, 3, 17.5);
    assert.equal(grid.regularGrid(asymmetric), null, "native mirror pairing requires a symmetric half-step phase");
    assert.equal(grid.generateSupport(asymmetric), null);
    const nearMirror = regularPositions(16, 3, 11.25000005);
    assert.equal(
      grid.regularGrid(nearMirror),
      null,
      "mirror pairing must use the native 1e-9 unit-vector tolerance",
    );
    const laterRingDrift = positions.map(position => ({ ...position }));
    laterRingDrift[17].azimuth += 5e-8;
    assert.equal(
      grid.regularGrid(laterRingDrift),
      null,
      "mirror pairing must inspect actual directions in every ring",
    );

    const irregular = positions.slice(0, -2).concat([{ azimuth: 0, elevation: 90 }]);
    assert.equal(grid.regularGrid(irregular), null);
    assert.equal(grid.generateSupport(irregular), null);
    assert.deepEqual(grid.provenance(null), {
      version: 1,
      state: "unavailable",
      method: null,
      file: null,
      sha256: null,
      azimuthSteps: null,
      elevationSteps: null,
      vertices: null,
      faces: null,
      reason: "positions-do-not-form-a-regular-lat-long-grid",
    });
    const nullDirection = JSON.parse(JSON.stringify(support.data));
    nullDirection.positions[1].azimuth = null;
    assert.throws(
      () => grid.validateSupport(Buffer.from(JSON.stringify(nullDirection)), positions),
      /三角支持方向顺序不匹配/,
    );
    const overflowingInverse = JSON.parse(JSON.stringify(support.data));
    overflowingInverse.faces[0].inverse[0] = [1e308, 1e308, 1e308];
    assert.throws(
      () => grid.validateSupport(Buffer.from(JSON.stringify(overflowingInverse)), positions),
      /三角支持逆矩阵不匹配/,
    );

    const h5 = await import(pathToFileURL(path.resolve("node_modules/h5wasm/dist/node/hdf5_hl.js")));
    await h5.ready;
    const writeSofa = (name, directions) => {
      const target = path.join(root, name), file = new h5.File(target, "w");
      file.create_attribute("SOFAConventions", "SimpleFreeFieldHRIR");
      file.create_attribute("ListenerShortName", name);
      const dataset = (datasetName, data, shape, attrs = {}) => {
        file.create_dataset({ name: datasetName, data, shape, dtype: "<d" });
        const created = file.get(datasetName);
        for (const [key, value] of Object.entries(attrs)) created.create_attribute(key, value);
      };
      dataset("ListenerPosition", [0, 0, 0], [1, 3], { Type: "cartesian", Units: "metre" });
      dataset("ListenerView", [1, 0, 0], [1, 3], { Type: "cartesian", Units: "metre" });
      dataset("ListenerUp", [0, 0, 1], [1, 3], { Type: "cartesian", Units: "metre" });
      dataset("ReceiverPosition", [0, 0.09, 0, 0, -0.09, 0], [2, 3, 1], { Type: "cartesian", Units: "metre" });
      dataset("Data.SamplingRate", [48000], [1], { Units: "hertz" });
      dataset("SourcePosition", directions.flatMap(point => [point.azimuth, point.elevation, 1.2]), [directions.length, 3], {
        Type: "spherical",
        Units: "degree, degree, metre",
      });
      const impulses = new Float64Array(directions.length * 2 * 32);
      for (let index = 0; index < directions.length; index++) {
        impulses[index * 64] = 1;
        impulses[index * 64 + 32] = 0.5;
      }
      dataset("Data.IR", impulses, [directions.length, 2, 32]);
      dataset("Data.Delay", [0, 0], [1, 2]);
      file.close();
      return target;
    };

    const regularSofa = writeSofa("regular.sofa", positions);
    const firstStore = path.join(root, "first");
    const imported = await importInWorker(regularSofa, firstStore);
    assert.equal(imported.triangleSupport, true);
    const firstRoot = path.join(firstStore, `hrtf-${imported.id}`);
    const manifest = JSON.parse(fs.readFileSync(path.join(firstRoot, "hrtf-set.json"), "utf8"));
    assert.equal(manifest.triangleSupportFile, grid.TRIANGLE_FILE);
    const importedSupportBytes = fs.readFileSync(path.join(firstRoot, grid.TRIANGLE_FILE));
    const importedSupport = {
      method: grid.METHOD,
      sha256: grid.sha256(importedSupportBytes),
      azimuthSteps: 16,
      elevationSteps: 3,
      vertices: 34,
      faces: 64,
    };
    assert.equal(manifest.triangleSupportSha256, importedSupport.sha256);
    assert.deepEqual(manifest.processing.triangleSupport, grid.provenance(importedSupport));
    grid.validateSupport(importedSupportBytes, manifest.positions);
    assert.deepEqual(manifest.source.selection, {
      version: 1,
      method: "direct-measurement",
      reason: "imported-personal-sofa-measurement",
      referenceSubject: null,
    });
    assert.equal(library.info(firstStore, imported.id).triangleSupport, true);
    assert.equal(library.info(firstStore, imported.id).selectionReason, "imported-personal-sofa-measurement");

    const archive = library.exportArchive(firstStore, imported.id, root);
    const payload = JSON.parse(zlib.gunzipSync(fs.readFileSync(archive.path)).toString("utf8"));
    assert.deepEqual(Buffer.from(payload.files.find(file => file.name === grid.TRIANGLE_FILE).data, "base64"), importedSupportBytes);
    assert(library.validate(payload).has(grid.TRIANGLE_FILE));
    const secondStore = path.join(root, "second");
    const roundTrip = library.importArchive(secondStore, archive.path);
    assert.equal(roundTrip.id, imported.id);
    assert.deepEqual(
      fs.readFileSync(path.join(secondStore, `hrtf-${roundTrip.id}`, grid.TRIANGLE_FILE)),
      importedSupportBytes,
    );

    const expectInvalid = (mutator, pattern) => {
      const copy = JSON.parse(JSON.stringify(payload));
      mutator(copy);
      assert.throws(() => library.validate(copy), pattern);
    };
    expectInvalid(copy => {
      const file = copy.files.find(entry => entry.name === grid.TRIANGLE_FILE);
      const changed = Buffer.from(file.data, "base64");
      changed[changed.length - 2] ^= 1;
      file.data = changed.toString("base64");
    }, /响应数据损坏或校验失败/);
    expectInvalid(copy => { copy.manifest.triangleSupportSha256 = "0".repeat(64); }, /三角支持摘要不匹配/);
    expectInvalid(copy => { copy.manifest.processing.triangleSupport.faces += 1; }, /三角支持溯源信息不一致/);
    expectInvalid(copy => { copy.manifest.processing.triangleSupport.state = "unavailable"; }, /三角支持溯源信息不一致/);
    expectInvalid(copy => {
      copy.files = copy.files.filter(entry => entry.name !== grid.TRIANGLE_FILE);
    }, /三角支持文件缺失/);
    expectInvalid(copy => {
      delete copy.manifest.triangleSupportFile;
      delete copy.manifest.triangleSupportSha256;
      copy.manifest.processing.triangleSupport = grid.provenance(null);
    }, /档案包含未声明的三角支持/);
    expectInvalid(copy => {
      delete copy.manifest.processing.triangleSupport;
    }, /三角支持溯源信息不一致/);
    expectInvalid(copy => {
      copy.manifest.positions.forEach(position => {
        position.dry = grid.TRIANGLE_FILE;
        position.wet = grid.TRIANGLE_FILE;
      });
      copy.files = copy.files.filter(entry => entry.name === grid.TRIANGLE_FILE);
    }, /方向或响应文件缺失/);

    const irregularSofa = writeSofa("irregular.sofa", Array.from({ length: 8 }, (_, index) => ({
      azimuth: index * 45,
      elevation: 0,
    })));
    const irregularImport = await importInWorker(irregularSofa, firstStore);
    assert.equal(irregularImport.triangleSupport, false);
    const irregularRoot = path.join(firstStore, `hrtf-${irregularImport.id}`);
    const irregularManifest = JSON.parse(fs.readFileSync(path.join(irregularRoot, "hrtf-set.json"), "utf8"));
    assert.equal(irregularManifest.triangleSupportFile, undefined);
    assert.deepEqual(irregularManifest.processing.triangleSupport, grid.provenance(null));
    assert.equal(fs.existsSync(path.join(irregularRoot, grid.TRIANGLE_FILE)), false);
    const legacy = library.exportArchive(firstStore, irregularImport.id, root);
    const legacyPayload = JSON.parse(zlib.gunzipSync(fs.readFileSync(legacy.path)).toString("utf8"));
    assert.equal(library.validate(legacyPayload).has(grid.TRIANGLE_FILE), false);
    delete legacyPayload.manifest.processing.triangleSupport;
    assert.equal(library.validate(legacyPayload).has(grid.TRIANGLE_FILE), false);

    console.log("Personal HRTF triangle grid: topology, mirrored directions, inverses, deterministic digest, SOFA import, pHRTF round-trip and tamper rejection passed.");
  } finally {
    if (previousHelper === undefined) delete process.env.SDA_DIFFUSE_FIELD_HELPER;
    else process.env.SDA_DIFFUSE_FIELD_HELPER = previousHelper;
    fs.rmSync(root, { recursive: true, force: true });
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
