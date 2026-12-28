const fs = require("node:fs");
const path = require("node:path");

const VERSION = 1;
const CATALOG_VERSION = "sadie-ii-subjects-v1";
const SUBJECTS = ["ku100", ...Array.from({ length: 18 }, (_, index) => `h${index + 3}`)];
const FEATURES = {
  headWidthMm: { min: 100, max: 220, scale: 35 },
  headLengthMm: { min: 140, max: 280, scale: 45 },
  headHeightMm: { min: 150, max: 320, scale: 45 },
  interauralDistanceMm: { min: 80, max: 220, scale: 35 },
  earLengthMm: { min: 30, max: 100, scale: 20 },
  earWidthMm: { min: 15, max: 70, scale: 15 },
  earProtrusionMm: { min: 0, max: 70, scale: 18 },
};
const FEATURE_KEYS = Object.keys(FEATURES);
const ALIASES = Object.assign(Object.create(null), {
  headWidth: "headWidthMm",
  headLength: "headLengthMm",
  headHeight: "headHeightMm",
  interauralDistance: "interauralDistanceMm",
  earLength: "earLengthMm",
  earWidth: "earWidthMm",
  earProtrusion: "earProtrusionMm",
  ...Object.fromEntries(FEATURE_KEYS.map(key => [key, key])),
});

const isObject = value => Boolean(value) && typeof value === "object" && !Array.isArray(value);
const round = (value, digits = 6) => Number(value.toFixed(digits));
const validSubject = value => typeof value === "string" && SUBJECTS.includes(value);

function bundledRoot() {
  const roots = [
    path.join(__dirname, "native-renderer", "hrtf-assets"),
    process.resourcesPath && path.join(process.resourcesPath, "native-renderer", "hrtf-assets"),
  ].filter(Boolean);
  const root = roots.find(candidate => fs.existsSync(candidate));
  if (!root) throw new Error("找不到内置实测 HRTF 资产");
  return root;
}

function sourceDirectory(subject) {
  return subject === "ku100" ? "hrtf" : `hrtf-${subject}`;
}

function normalizeFeatures(input) {
  const features = {};
  const ignored = [];
  if (!isObject(input)) return { features, ignored };
  for (const [rawKey, rawValue] of Object.entries(input)) {
    const key = Object.prototype.hasOwnProperty.call(ALIASES, rawKey) ? ALIASES[rawKey] : null;
    if (!key || !Number.isFinite(rawValue)) continue;
    const range = FEATURES[key];
    if (rawValue < range.min || rawValue > range.max) {
      ignored.push(key);
      continue;
    }
    features[key] = rawValue;
  }
  return { features, ignored };
}

function requestedFeatureInput(assessment) {
  const candidates = [
    assessment?.anthropometrics,
    assessment?.anthropometry,
    assessment?.headMeasurements,
    assessment?.features,
  ].filter(isObject);
  const merged = {};
  for (const candidate of candidates) {
    for (const [rawKey, value] of Object.entries(candidate)) {
      if (Object.prototype.hasOwnProperty.call(ALIASES, rawKey)) merged[rawKey] = value;
    }
  }
  return normalizeFeatures(merged);
}

function manifestFeatures(manifest) {
  const candidates = [
    manifest?.source?.anthropometrics,
    manifest?.source?.anthropometry,
    manifest?.source?.features,
    manifest?.anthropometrics,
    manifest?.features,
  ].filter(isObject);
  const merged = {};
  for (const candidate of candidates) {
    for (const [rawKey, value] of Object.entries(candidate)) {
      if (Object.prototype.hasOwnProperty.call(ALIASES, rawKey)) merged[rawKey] = value;
    }
  }
  return normalizeFeatures(merged).features;
}

function loadCatalog(root) {
  const candidates = [];
  const incompatible = [];
  for (const subject of SUBJECTS) {
    const directory = path.join(root, sourceDirectory(subject));
    const manifestPath = path.join(directory, "hrtf-set.json");
    try {
      const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
      if (manifest?.sampleRate !== 48000 || manifest.completeSubject !== true
        || !Array.isArray(manifest.positions) || manifest.positions.length < 8) {
        incompatible.push(subject);
        continue;
      }
      candidates.push({
        subject,
        features: manifestFeatures(manifest),
        sourceName: typeof manifest.source?.name === "string" ? manifest.source.name : subject.toUpperCase(),
      });
    } catch {
      incompatible.push(subject);
    }
  }
  return { candidates, incompatible };
}

function normalizedRange(candidates, key) {
  const values = candidates
    .map(candidate => candidate.features[key])
    .filter(Number.isFinite);
  if (!values.length) return null;
  const min = Math.min(...values), max = Math.max(...values);
  return {
    min,
    max,
    scale: Math.max(max - min, FEATURES[key].scale),
  };
}

function normalizeValue(value, range) {
  if (!range || !Number.isFinite(value)) return null;
  if (range.max === range.min) return 0.5;
  return round(Math.min(1, Math.max(0, (value - range.min) / (range.max - range.min))));
}

function subjectiveEvidence(assessment) {
  const evidence = Object.fromEntries(SUBJECTS.map(subject => [subject, 0]));
  if (validSubject(assessment?.previousHead)) evidence[assessment.previousHead] += 1.5;
  if (Array.isArray(assessment?.history)) {
    for (const entry of assessment.history.slice(-1000)) {
      const subject = typeof entry === "string"
        ? entry
        : entry?.referenceSubject ?? entry?.selectedSubject ?? entry?.subject;
      if (validSubject(subject)) evidence[subject] += 0.5;
    }
  }
  const addAnswers = (values, weight) => {
    if (!Array.isArray(values)) return;
    for (const answer of values.slice(-2000)) {
      if (!validSubject(answer?.subject)) continue;
      if (answer.response === true) evidence[answer.subject] += weight;
      else if (answer.response === false) evidence[answer.subject] -= weight * 0.25;
      if (Number.isFinite(answer.error) && answer.error >= 0) {
        evidence[answer.subject] += weight * 0.5 * Math.max(0, 1 - answer.error / 90);
      }
    }
  };
  addAnswers(assessment?.answers, 1);
  addAnswers(assessment?.confirmations, 2);
  for (const subject of SUBJECTS) evidence[subject] = round(Math.max(0, evidence[subject]), 4);
  return evidence;
}

function fallbackRecommendation(catalog, assessment, requested, ignoredFeatures) {
  const evidence = subjectiveEvidence(assessment);
  const compatible = new Set(catalog.candidates.map(candidate => candidate.subject));
  const requestedExplicit = validSubject(assessment?.referenceSubject) ? assessment.referenceSubject : null;
  const explicit = requestedExplicit && compatible.has(requestedExplicit) ? requestedExplicit : null;
  const neutralSubject = compatible.has("ku100") ? "ku100" : catalog.candidates[0].subject;
  const evidenceMax = Math.max(...catalog.candidates.map(candidate => evidence[candidate.subject]));
  const ranked = catalog.candidates.map(candidate => ({
    subject: candidate.subject,
    score: explicit
      ? candidate.subject === explicit ? 1 : evidenceMax ? round(evidence[candidate.subject] / evidenceMax) : 0
      : evidenceMax ? round(evidence[candidate.subject] / evidenceMax) : candidate.subject === neutralSubject ? 1 : 0,
    coverage: 0,
    compatible: true,
    matchedFeatures: [],
    normalizedFeatures: {},
    evidence: evidence[candidate.subject],
  }));
  ranked.sort((left, right) => {
    if (explicit) {
      const explicitOrder = Number(right.subject === explicit) - Number(left.subject === explicit);
      if (explicitOrder) return explicitOrder;
    }
    return right.score - left.score
      || right.evidence - left.evidence
      || SUBJECTS.indexOf(left.subject) - SUBJECTS.indexOf(right.subject);
  });
  const selected = explicit ?? ranked[0].subject;
  const hasSubjectiveEvidence = evidenceMax > 0;
  const method = explicit
    ? "explicit-reference-subject"
    : hasSubjectiveEvidence ? "prior-subjective-selection" : "neutral-default-subject";
  const reason = explicit
    ? "caller-requested-reference-subject"
    : hasSubjectiveEvidence ? "no-anthropometric-bank-match-used-prior-subjective-selection"
      : neutralSubject === "ku100"
        ? "no-bank-features-or-prior-selection-used-ku100-default"
        : "no-bank-features-or-prior-selection-used-first-compatible-default";
  const limitations = [];
  if (Object.keys(requested).length) limitations.push("bank-anthropometric-features-unavailable");
  else limitations.push("listener-anthropometric-features-not-supplied");
  if (ignoredFeatures.length) limitations.push(`ignored-out-of-range-features:${ignoredFeatures.join(",")}`);
  if (requestedExplicit && !explicit) {
    limitations.push(`requested-reference-subject-unavailable:${requestedExplicit}`);
  }
  if (validSubject(assessment?.previousHead) && !compatible.has(assessment.previousHead)) {
    limitations.push(`requested-prior-selection-unavailable:${assessment.previousHead}`);
  }
  if (explicit) limitations.push("explicit-reference-subject-not-feature-matched");
  else if (hasSubjectiveEvidence) limitations.push("prior-selection-is-subjective-not-an-ear-measurement");
  else limitations.push("neutral-default-has-no-listener-specific-evidence");
  if (catalog.incompatible.length) limitations.push(`incompatible-candidates:${catalog.incompatible.join(",")}`);
  return {
    version: VERSION,
    catalogVersion: CATALOG_VERSION,
    method,
    selectedSubject: selected,
    reason,
    confidence: explicit ? 0.5 : hasSubjectiveEvidence ? 0.35 : 0.1,
    requestedFeatures: requested,
    usedFeatures: [],
    missingFeatures: Object.keys(requested),
    normalizedRequestedFeatures: {},
    candidates: ranked,
    limitations,
    deterministic: true,
  };
}

function featureRecommendation(catalog, assessment, requested, ignoredFeatures) {
  const keys = Object.keys(requested);
  const ranges = Object.fromEntries(keys.map(key => [key, normalizedRange(catalog.candidates, key)]));
  const availableKeys = keys.filter(key => ranges[key]);
  if (!availableKeys.length) return null;
  const evidence = subjectiveEvidence(assessment);
  const normalizedRequestedFeatures = Object.fromEntries(availableKeys.map(key => [
    key,
    normalizeValue(requested[key], ranges[key]),
  ]));
  const ranked = catalog.candidates.map(candidate => {
    const matchedFeatures = availableKeys.filter(key => Number.isFinite(candidate.features[key]));
    const normalizedFeatures = Object.fromEntries(matchedFeatures.map(key => [
      key,
      normalizeValue(candidate.features[key], ranges[key]),
    ]));
    const distances = matchedFeatures.map(key =>
      Math.abs(requested[key] - candidate.features[key]) / ranges[key].scale);
    const coverage = matchedFeatures.length / keys.length;
    const accuracy = distances.length ? 1 / (1 + distances.reduce((sum, value) => sum + value, 0) / distances.length) : 0;
    return {
      subject: candidate.subject,
      score: round(accuracy * coverage),
      coverage: round(coverage),
      compatible: true,
      matchedFeatures,
      normalizedFeatures,
      evidence: evidence[candidate.subject],
    };
  });
  ranked.sort((left, right) => right.score - left.score
    || right.evidence - left.evidence
    || SUBJECTS.indexOf(left.subject) - SUBJECTS.indexOf(right.subject));
  const selected = ranked[0];
  const missingFeatures = keys.filter(key => !availableKeys.includes(key));
  const limitations = [];
  if (missingFeatures.length) limitations.push(`bank-features-missing:${missingFeatures.join(",")}`);
  if (selected.coverage < 1) limitations.push(`selected-feature-coverage:${selected.coverage}`);
  if (catalog.incompatible.length) limitations.push(`incompatible-candidates:${catalog.incompatible.join(",")}`);
  if (ignoredFeatures.length) limitations.push(`ignored-out-of-range-features:${ignoredFeatures.join(",")}`);
  limitations.push("catalog-features-describe-bank-subjects-not-validated-listener-measurements");
  return {
    version: VERSION,
    catalogVersion: CATALOG_VERSION,
    method: "anthropometric-feature-match-v1",
    selectedSubject: selected.subject,
    reason: "nearest-compatible-bank-feature-vector",
    // Confidence reflects both feature coverage and measured distance. A
    // single wildly different feature must not be presented as a near-exact
    // match merely because the candidate supplied that one field.
    confidence: round(Math.min(0.95, 0.05 + 0.9 * selected.score), 3),
    requestedFeatures: requested,
    usedFeatures: availableKeys,
    missingFeatures,
    normalizedRequestedFeatures,
    candidates: ranked,
    limitations,
    deterministic: true,
  };
}

/** Deterministic, offline ranking over the bundled measured-subject bank. */
function recommend(assessment, options = {}) {
  const root = options.root ?? bundledRoot();
  const catalog = loadCatalog(root);
  if (!catalog.candidates.length) throw new Error("没有兼容的内置 HRTF 受试者");
  const { features: requested, ignored: ignoredFeatures } = requestedFeatureInput(assessment);
  const featureMatch = Object.keys(requested).length
    ? featureRecommendation(catalog, assessment, requested, ignoredFeatures)
    : null;
  return featureMatch ?? fallbackRecommendation(catalog, assessment, requested, ignoredFeatures);
}

function selectionRecord(recommendation) {
  return {
    version: recommendation.version,
    recommendationVersion: recommendation.version,
    catalogVersion: recommendation.catalogVersion,
    method: recommendation.method,
    selectedSubject: recommendation.selectedSubject,
    referenceSubject: recommendation.selectedSubject,
    reason: recommendation.reason,
    confidence: recommendation.confidence,
    requestedFeatures: recommendation.requestedFeatures,
    usedFeatures: recommendation.usedFeatures,
    missingFeatures: recommendation.missingFeatures,
    candidates: recommendation.candidates.map(candidate => ({
      subject: candidate.subject,
      score: candidate.score,
      coverage: candidate.coverage,
      compatible: candidate.compatible,
      matchedFeatures: candidate.matchedFeatures,
    })),
    limitations: recommendation.limitations,
  };
}

module.exports = {
  CATALOG_VERSION,
  FEATURES,
  SUBJECTS,
  VERSION,
  bundledRoot,
  loadCatalog,
  normalizeFeatures,
  recommend,
  selectionRecord,
  sourceDirectory,
  subjectiveEvidence,
};
