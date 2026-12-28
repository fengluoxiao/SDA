import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";

const require = createRequire(import.meta.url);
const { defaults, validate, read } = require("../listening-profile.cjs");

const legacyFour = { rear: 1, height: 1, bassDb: 0, trebleDb: 0 };
const legacyFive = { ...legacyFour, diffuseFieldTuning: true };

test("defaults keep both diffuse-field switches off", () => {
  assert.deepEqual(defaults, {
    rear: 1,
    height: 1,
    bassDb: 0,
    trebleDb: 0,
    diffuseFieldTuning: false,
    perSourceDiffuseField: false,
  });
});

test("legacy profiles remain readable with per-source processing off", () => {
  assert.deepEqual(validate(legacyFour), defaults);
  assert.deepEqual(validate(legacyFive), {
    ...legacyFive,
    perSourceDiffuseField: false,
  });
  assert.deepEqual(read(legacyFour), defaults);
});

test("per-source processing is accepted only when full diffuse-field tuning is enabled", () => {
  assert.deepEqual(
    validate({ ...legacyFour, diffuseFieldTuning: true, perSourceDiffuseField: true }),
    { ...legacyFour, diffuseFieldTuning: true, perSourceDiffuseField: true },
  );
  assert.throws(
    () => validate({ ...legacyFour, diffuseFieldTuning: false, perSourceDiffuseField: true }),
    /逐声源扩散场需要先开启完全扩散场调音/,
  );
  assert.throws(
    () => validate({ ...legacyFour, perSourceDiffuseField: true }),
    /逐声源扩散场需要先开启完全扩散场调音/,
  );
});

test("invalid types, unknown fields and illegal dependencies fall back safely on read", () => {
  assert.throws(
    () => validate({ ...legacyFive, perSourceDiffuseField: "true" }),
    /试听参数无效/,
  );
  assert.throws(
    () => validate({ ...legacyFive, perSourceDiffuseField: true, extra: true }),
    /试听参数无效/,
  );
  assert.deepEqual(
    read({ ...legacyFour, diffuseFieldTuning: false, perSourceDiffuseField: true }),
    defaults,
  );
});
