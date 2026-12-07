"""Compare six fixed HRTF compensation recipes without changing prior gates.

Only front/left/rear scenes select a recipe. Previously seen upper/lower scenes
and 16 fresh geometry/head-pose scenes are reported as separate validation sets.
"""
import argparse
import hashlib
import json
import math
import subprocess
from pathlib import Path

RECIPES = {f"erb{radius}-cap{cap}" for radius in ("025", "050", "100") for cap in (3, 6)}
RECIPES.update({"erb025-cap9", "erb050-cap9"})


def mean(values):
    return sum(values) / len(values)


def metrics(rows, name):
    pairs = [(s, next(v for v in s["variants"] if v["name"] == name)) for s in rows]
    power = mean([v["mono"]["powerRmsDb"] for _, v in pairs])
    coherence = mean([v["mono"]["meanAbsoluteCoherenceError"] for _, v in pairs])
    baseline_power = mean([s["baseline"]["powerRmsDb"] for s in rows])
    baseline_coherence = mean([s["baseline"]["meanAbsoluteCoherenceError"] for s in rows])
    spread = max((v["transient"]["p95Ms"] - v["transient"]["p05Ms"])
                 - (s["baselineTransient"]["p95Ms"] - s["baselineTransient"]["p05Ms"])
                 for s, v in pairs)
    result = {
        "scenes": len(rows), "baselinePowerRmsDbMean": baseline_power,
        "baselineCoherenceErrorMean": baseline_coherence,
        "powerRmsDbMean": power, "coherenceErrorMean": coherence,
        "powerRatioToBaseline": power / max(baseline_power, 1e-12),
        "coherenceRatioToBaseline": coherence / max(baseline_coherence, 1e-12),
        "worstPowerErrorIncreaseDb": max(v["mono"]["powerRmsDb"] - s["baseline"]["powerRmsDb"] for s, v in pairs),
        "worstCoherenceErrorIncrease": max(v["mono"]["meanAbsoluteCoherenceError"] - s["baseline"]["meanAbsoluteCoherenceError"] for s, v in pairs),
        "maximumAddedCentroidMs": max(v["addedCentroidMs"] for _, v in pairs),
        "maximumAddedP05P95SpreadMs": spread,
        "maximumTailAfter20msFraction": max(v["transient"]["tailAfter20msFraction"] for _, v in pairs),
        "maximumDiscardedCorrectionEnergyFraction": max(v["discardedCorrectionEnergyFraction"] for _, v in pairs),
        "maximumAbsLowBandItdChangeUs": max(abs(v["phase"]["lowBandItdChangeUs"]) for _, v in pairs),
    }
    # These seven thresholds are unchanged from summarize-two-input-extent.py.
    result["gates"] = {
        "meanPowerErrorAtLeast20PercentLower": result["powerRatioToBaseline"] <= 0.8,
        "meanCoherenceErrorAtLeast20PercentLower": result["coherenceRatioToBaseline"] <= 0.8,
        "noScenePowerRegressionOverHalfDb": result["worstPowerErrorIncreaseDb"] <= 0.5,
        "noSceneCoherenceRegressionOver005": result["worstCoherenceErrorIncrease"] <= 0.05,
        "centroidDelayWithin3p5msIncludingFixedDelay": result["maximumAddedCentroidMs"] <= 3.5,
        "transientSpreadIncreaseWithin5ms": spread <= 5.0,
        "tailAfter20msAtMostHalfPercent": result["maximumTailAfter20msFraction"] <= 0.005,
    }
    result["additionalChecks"] = {
        "finiteCorrectionLossAtMostOnePercent": result["maximumDiscardedCorrectionEnergyFraction"] <= 0.01,
        "lowBandItdChangeAtMost5us": result["maximumAbsLowBandItdChangeUs"] <= 5.0,
    }
    return result


def summarize(repo, out):
    raw = out / "short-compensation.json"
    data = json.loads(raw.read_text(encoding="utf-8"))
    baseline = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    assert data["baseline"] == baseline, "compile with SDA_SOURCE_COMMIT set explicitly"
    scenes = data["scenes"]
    assert len(scenes) == 62
    groups = {g: [s for s in scenes if s["group"] == g]
              for g in ("selection", "reusedValidation", "priorFreshValidation", "freshValidation")}
    assert [len(rows) for rows in groups.values()] == [18, 12, 16, 16]
    for group, rows in groups.items():
        if group == "freshValidation":
            expected = {(p, w, sign) for p in ("near-front-upper", "far-left-rear", "rear-upper", "rear-lower")
                        for w in (35, 95) for sign in (-1, 1)}
            actual = {(s["name"], s["widthDegrees"], -1 if s["head"][2] < 0 else 1) for s in rows}
            assert actual == expected and all(s["heightDegrees"] == 45 for s in rows)
        elif group == "priorFreshValidation":
            expected = {(p, w, sign) for p in ("right-front", "left-rear", "right-upper", "left-lower")
                        for w in (45, 75) for sign in (-1, 1)}
            actual = {(s["name"], s["widthDegrees"], -1 if s["head"][2] < 0 else 1) for s in rows}
            assert actual == expected and all(s["heightDegrees"] == 15 for s in rows)
        else:
            names = ("front", "left", "rear") if group == "selection" else ("upper", "lower")
            assert {(s["name"], s["widthDegrees"], s["heightDegrees"]) for s in rows} == {
                (p, w, h) for p in names for w in (30, 60, 90) for h in (0, 30)}
        for s in rows:
            assert {v["name"] for v in s["variants"]} == RECIPES
            for v in s["variants"]:
                assert v["nativeAnalyticRelativeError"] < 1e-5
                assert v["maximumCoefficientGainDb"] <= v["capDb"] + 1e-9
                assert v["minimumCoefficientGainDb"] >= -v["capDb"] - 1e-9
                assert v["transient"]["energy"] > 0
                assert all(math.isfinite(v["mono"][key]) for key in ("powerRmsDb", "meanAbsoluteCoherenceError"))
                assert len(v["mono"]["bands"]) == 24
    groups["all"] = scenes
    variants = [{"name": name, "groups": {g: metrics(rows, name) for g, rows in groups.items()}}
                for name in sorted(RECIPES)]
    chosen = min(variants, key=lambda v: v["groups"]["selection"]["powerRatioToBaseline"]
                 + v["groups"]["selection"]["coherenceRatioToBaseline"])
    # Ensure the old reference and the unmodified controls have not silently
    # changed while adding correction. Previous validation is already known.
    old_path = repo / "docs/two-input-object-extent-receipt-2026-12-07.json"
    old = json.loads(old_path.read_text(encoding="utf-8"))
    for group, old_group in (("selection", "selection"), ("reusedValidation", "validation")):
        rows = groups[group]
        assert abs(mean([s["baseline"]["powerRmsDb"] for s in rows]) - old["baselineMetrics"][old_group]["powerRmsDbMean"]) < 1e-8
        for control, delays in (("uncorrectedShort", [23, 71]), ("previousLong", [149, 379])):
            previous = next(v for v in old["variants"] if v["delays"] == delays)["groups"][old_group]
            for field, previous_field in (("powerRmsDb", "powerRmsDbMean"), ("meanAbsoluteCoherenceError", "coherenceErrorMean")):
                assert abs(mean([s[control][field] for s in rows]) - previous[previous_field]) < 1e-8
    eligible = all(all(chosen["groups"][g][field].values())
                   for g in ("selection", "reusedValidation", "priorFreshValidation", "freshValidation")
                   for field in ("gates", "additionalChecks"))
    result = {
        "baseline": baseline, "scope": data["scope"], "sceneCount": len(scenes),
        "nativeCorrectedComparisons": len(scenes) * len(RECIPES),
        "fixedAdditionalFilterDelayMs": data["extraFilterDelaySamples"] / 48.0,
        "chosenOnSelectionDirections": chosen["name"], "variants": variants,
        "eligibleForStaticAuditionUnderUnchangedGates": eligible,
        "productionEnabled": False, "movingObjectsVerified": False, "deviceListeningVerified": False,
        "previousControlsVerifiedUnchanged": True,
        "previousReceiptSha256": hashlib.sha256(old_path.read_bytes()).hexdigest(),
        "rawSha256": hashlib.sha256(raw.read_bytes()).hexdigest(),
        "sourceSha256": hashlib.sha256((repo / "apps/native-renderer/src/short_extent_compensation.rs").read_bytes()).hexdigest(),
        "parentSourceSha256": hashlib.sha256((repo / "apps/native-renderer/src/object_extent_experiment.rs").read_bytes()).hexdigest(),
        "maximumNativeAnalyticRelativeError": max(v["nativeAnalyticRelativeError"] for s in scenes for v in s["variants"]),
    }
    (out / "summary.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    summarize(Path(__file__).resolve().parents[1], args.output.resolve())
