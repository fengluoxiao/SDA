const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const vm = require("node:vm");

const recommender = require("../../apps/desktop/personal-hrtf-recommend.cjs");
const generated = require("../../apps/desktop/generated-hrtf.cjs");

async function main() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sda-hrtf-recommend-"));
  try {
    const defaultResult = recommender.recommend({});
    assert.equal(defaultResult.version, 1);
    assert.equal(defaultResult.method, "neutral-default-subject");
    assert.equal(defaultResult.selectedSubject, "ku100");
    assert.equal(defaultResult.candidates.length, 19);
    assert.equal(defaultResult.usedFeatures.length, 0);
    assert.equal(defaultResult.confidence, 0.1);
    assert(defaultResult.limitations.includes("listener-anthropometric-features-not-supplied"));

    const prior = recommender.recommend({ previousHead: "h7" });
    assert.equal(prior.method, "prior-subjective-selection");
    assert.equal(prior.selectedSubject, "h7");
    assert.equal(prior.candidates[0].subject, "h7");
    assert.equal(prior.confidence, 0.35);
    assert(prior.limitations.includes("prior-selection-is-subjective-not-an-ear-measurement"));

    const explicit = recommender.recommend({
      referenceSubject: "h4",
      previousHead: "h7",
      answers: [{ subject: "h7", response: true, error: 0 }],
    });
    assert.equal(explicit.method, "explicit-reference-subject");
    assert.equal(explicit.selectedSubject, "h4");
    assert.equal(explicit.candidates[0].subject, "h4");
    assert(explicit.limitations.includes("explicit-reference-subject-not-feature-matched"));

    const history = recommender.recommend({
      previousHead: "h7",
      history: ["h9", "h9"],
      answers: [{ subject: "h9", response: true, error: 0 }],
    });
    assert.equal(history.selectedSubject, "h9");
    assert.equal(history.candidates[0].subject, "h9");

    const unavailable = recommender.recommend({
      previousHead: "h7",
      anthropometrics: { headWidthMm: 155, headLengthMm: 195 },
    });
    assert.equal(unavailable.method, "prior-subjective-selection");
    assert.equal(unavailable.selectedSubject, "h7");
    assert.deepEqual(unavailable.requestedFeatures, { headWidthMm: 155, headLengthMm: 195 });
    assert.deepEqual(unavailable.usedFeatures, []);
    assert(unavailable.limitations.includes("bank-anthropometric-features-unavailable"));

    const ignored = recommender.recommend({ headMeasurements: { headWidthMm: 9999 } });
    assert.deepEqual(ignored.requestedFeatures, {});
    assert(ignored.limitations.includes("ignored-out-of-range-features:headWidthMm"));

    const catalog = path.join(root, "catalog");
    for (const subject of recommender.SUBJECTS) {
      const directory = path.join(catalog, recommender.sourceDirectory(subject));
      fs.mkdirSync(directory, { recursive: true });
      const features = {
        headWidthMm: subject === "h5" ? 156 : subject === "ku100" ? 172 : 145,
        headLengthMm: subject === "h5" ? 198 : subject === "ku100" ? 214 : 184,
      };
      fs.writeFileSync(path.join(directory, "hrtf-set.json"), JSON.stringify({
        sampleRate: 48000,
        completeSubject: true,
        positions: Array.from({ length: 8 }, () => ({ azimuth: 0, elevation: 0 })),
        source: { name: subject, features },
      }));
    }
    const assessment = {
      anthropometrics: { headWidth: 155, headLengthMm: 197 },
      previousHead: "h10",
    };
    const featureMatch = recommender.recommend(assessment, { root: catalog });
    assert.equal(featureMatch.method, "anthropometric-feature-match-v1");
    assert.equal(featureMatch.selectedSubject, "h5");
    assert.deepEqual(featureMatch.usedFeatures, ["headWidthMm", "headLengthMm"]);
    assert.deepEqual(featureMatch.requestedFeatures, { headWidthMm: 155, headLengthMm: 197 });
    assert.equal(featureMatch.normalizedRequestedFeatures.headWidthMm, 0.37037);
    assert.equal(featureMatch.candidates[0].subject, "h5");
    assert.equal(featureMatch.candidates[0].coverage, 1);
    assert(featureMatch.candidates[0].score > featureMatch.candidates[1].score);
    assert(featureMatch.candidates[0].normalizedFeatures.headWidthMm > 0.1);
    assert(featureMatch.confidence > 0.8);
    assert.deepEqual(
      recommender.recommend(assessment, { root: catalog }),
      featureMatch,
      "recommendation must be deterministic",
    );
    const distant = recommender.recommend({
      anthropometrics: { headWidthMm: 220 },
    }, { root: catalog });
    assert(distant.candidates[0].score < 0.6, "distant single-feature fit was overstated");
    assert(distant.confidence < 0.6, "confidence ignored normalized feature distance");

    const reducedCatalog = path.join(root, "reduced-catalog");
    for (const subject of ["h3", "h4"]) {
      const directory = path.join(reducedCatalog, recommender.sourceDirectory(subject));
      fs.mkdirSync(directory, { recursive: true });
      fs.writeFileSync(path.join(directory, "hrtf-set.json"), JSON.stringify({
        sampleRate: 48000,
        completeSubject: true,
        positions: Array.from({ length: 8 }, () => ({ azimuth: 0, elevation: 0 })),
        source: { name: subject },
      }));
    }
    const unavailableExplicit = recommender.recommend({
      referenceSubject: "ku100",
      previousHead: "ku100",
    }, { root: reducedCatalog });
    assert.equal(unavailableExplicit.method, "neutral-default-subject");
    assert.equal(unavailableExplicit.selectedSubject, "h3");
    assert.equal(unavailableExplicit.reason, "no-bank-features-or-prior-selection-used-first-compatible-default");
    assert(unavailableExplicit.limitations.includes("requested-reference-subject-unavailable:ku100"));
    assert(unavailableExplicit.limitations.includes("requested-prior-selection-unavailable:ku100"));
    assert(unavailableExplicit.candidates.every(candidate => ["h3", "h4"].includes(candidate.subject)));

    const savedAssessment = {
      version: 7,
      previousHead: "h7",
      referenceSubject: "h7",
      answers: [{ subject: "h7", response: true, error: 0 }],
    };
    const store = path.join(root, "store");
    const generatedResult = await generated.generate(undefined, savedAssessment, store);
    assert.equal(generatedResult.referenceSubject, "h7");
    assert.equal(generatedResult.selection.method, "explicit-reference-subject");
    const profile = path.join(store, `hrtf-${generatedResult.id}`);
    const storedAssessment = JSON.parse(fs.readFileSync(path.join(profile, "assessment.json"), "utf8"));
    assert.equal(storedAssessment.version, 7);
    assert.equal(storedAssessment.recommendation.selectedSubject, "h7");
    assert.equal(storedAssessment.recommendation.candidates.length, 19);
    const manifest = JSON.parse(fs.readFileSync(path.join(profile, "hrtf-set.json"), "utf8"));
    assert.equal(manifest.source.referenceSubject, "h7");
    assert.equal(manifest.source.selection.version, 1);
    assert.equal(manifest.source.selection.recommendationVersion, 1);
    assert.equal(manifest.source.selection.selectedSubject, "h7");
    assert.equal(manifest.source.selection.method, "explicit-reference-subject");
    assert.deepEqual(manifest.source.selection.requestedFeatures, {});
    assert.deepEqual(manifest.source.selection.usedFeatures, []);
    assert.equal(manifest.source.selection.candidates.length, 19);
    assert.equal(typeof manifest.source.selection.candidates[0].score, "number");
    assert.equal(manifest.source.selection.candidates[0].subject, "h7");
    assert.equal((await generated.generate(undefined, savedAssessment, store)).id, generatedResult.id);

    const main = fs.readFileSync(path.resolve("apps/desktop/main.cjs"), "utf8");
    const start = main.indexOf('ipcMain.handle("sda:recommend-personal-hrtf"');
    const end = main.indexOf('ipcMain.handle("sda:import-personal-hrtf"', start);
    let handler;
    vm.runInNewContext(main.slice(start, end), {
      ipcMain: { handle: (_, callback) => { handler = callback; } },
      personalHrtfRecommend: recommender,
    });
    assert.equal(handler(null, { previousHead: "h8" }).selectedSubject, "h8");
    assert.throws(() => handler(null, { huge: "x".repeat(1024 * 1024 + 1) }), /测试记录过大/);
    const preload = fs.readFileSync(path.resolve("apps/desktop/preload.cjs"), "utf8");
    assert.match(preload, /recommendPersonalHrtf:.*sda:recommend-personal-hrtf/);

    console.log("Personal HRTF recommender: deterministic offline fallback, explicit/history precedence, feature matching, persistence and IPC/preload reachability passed.");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
