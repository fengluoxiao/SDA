"""Evaluate the test-only two-input object-extent sweep. No song input.

The target is a specified uncorrelated sub-source model, not perceptual truth.
Candidate choice uses front/side/rear only; upper/lower scenes are held out.
"""
import argparse
import hashlib
import json
import math
import subprocess
from pathlib import Path


def mean(values):
    return sum(values) / len(values)


def summarize(repo, directory):
    raw = directory / "two-input-extent.json"
    data = json.loads(raw.read_text(encoding="utf-8"))
    baseline = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    assert data["baseline"] == baseline, "compile with SDA_SOURCE_COMMIT set to the checked-out baseline"
    expected = {(p, w, h) for p in ("front", "left", "rear", "upper", "lower")
                for w in (30, 60, 90) for h in (0, 30)}
    scenes = data["scenes"]
    assert len(scenes) == 30
    assert {(s["position"], s["widthDegrees"], s["heightDegrees"]) for s in scenes} == expected
    candidates = ((23, 71), (71, 197), (149, 379))
    for scene in scenes:
        assert scene["factorRelativeError"] < 1e-10
        assert {tuple(v["delays"]) for v in scene["variants"]} == set(candidates)
        for result in [scene["baseline"], scene["independentInputs"], *(v["mono"] for v in scene["variants"])]:
            assert len(result["bands"]) == 24
            assert math.isfinite(result["powerRmsDb"]) and result["powerRmsDb"] >= 0
            assert 0 <= result["meanAbsoluteCoherenceError"] <= 1.000001
            for band in result["bands"]:
                assert all(math.isfinite(v) for v in band["powerErrorDb"])
                assert -1.000001 <= band["coherenceError"] <= 1.000001
                assert 0 <= band["actualCoherence"] <= 1.000001
        for variant in scene["variants"]:
            assert variant["nativeAnalyticRelativeError"] < 1e-5
            assert variant["transient"]["energy"] > 0
    groups = {
        "selection": [s for s in scenes if s["position"] in ("front", "left", "rear")],
        "validation": [s for s in scenes if s["position"] in ("upper", "lower")],
        "all": scenes,
    }
    baseline_metrics = {
        key: {"scenes": len(rows),
              "powerRmsDbMean": mean([s["baseline"]["powerRmsDb"] for s in rows]),
              "coherenceErrorMean": mean([s["baseline"]["meanAbsoluteCoherenceError"] for s in rows])}
        for key, rows in groups.items()
    }
    results = []
    for delays in candidates:
        grouped = {}
        for group, rows in groups.items():
            pairs = [(s, next(v for v in s["variants"] if tuple(v["delays"]) == delays)) for s in rows]
            power = mean([v["mono"]["powerRmsDb"] for _, v in pairs])
            coherence = mean([v["mono"]["meanAbsoluteCoherenceError"] for _, v in pairs])
            maximum_spread = max((v["transient"]["p95Ms"] - v["transient"]["p05Ms"])
                                 - (s["baselineTransient"]["p95Ms"] - s["baselineTransient"]["p05Ms"])
                                 for s, v in pairs)
            metrics = {
                "powerRmsDbMean": power,
                "coherenceErrorMean": coherence,
                "powerRatioToBaseline": power / max(baseline_metrics[group]["powerRmsDbMean"], 1e-12),
                "coherenceRatioToBaseline": coherence / max(baseline_metrics[group]["coherenceErrorMean"], 1e-12),
                "worstPowerErrorIncreaseDb": max(v["mono"]["powerRmsDb"] - s["baseline"]["powerRmsDb"] for s, v in pairs),
                "worstCoherenceErrorIncrease": max(v["mono"]["meanAbsoluteCoherenceError"] - s["baseline"]["meanAbsoluteCoherenceError"] for s, v in pairs),
                "maximumAddedCentroidMs": max(v["addedCentroidMs"] for _, v in pairs),
                "maximumAddedP05P95SpreadMs": maximum_spread,
                "maximumTailAfter20msFraction": max(v["transient"]["tailAfter20msFraction"] for _, v in pairs),
            }
            # Predeclared conservative engineering gates, not auditory thresholds.
            metrics["gates"] = {
                "meanPowerErrorAtLeast20PercentLower": metrics["powerRatioToBaseline"] <= 0.8,
                "meanCoherenceErrorAtLeast20PercentLower": metrics["coherenceRatioToBaseline"] <= 0.8,
                "noScenePowerRegressionOverHalfDb": metrics["worstPowerErrorIncreaseDb"] <= 0.5,
                "noSceneCoherenceRegressionOver005": metrics["worstCoherenceErrorIncrease"] <= 0.05,
                "centroidDelayWithin3p5msIncludingFixedDelay": metrics["maximumAddedCentroidMs"] <= 3.5,
                "transientSpreadIncreaseWithin5ms": maximum_spread <= 5.0,
                "tailAfter20msAtMostHalfPercent": metrics["maximumTailAfter20msFraction"] <= 0.005,
            }
            grouped[group] = metrics
        results.append({"delays": delays, "groups": grouped})
    chosen = min(results, key=lambda r: r["groups"]["selection"]["powerRatioToBaseline"]
                 + r["groups"]["selection"]["coherenceRatioToBaseline"])
    fir = {
        "maximumDiscardedEnergyFraction": max(s["discardedFilterEnergyFraction"] for s in scenes),
        "independentInputsPowerRmsDbMean": mean([s["independentInputs"]["powerRmsDb"] for s in scenes]),
        "independentInputsCoherenceErrorMean": mean([s["independentInputs"]["meanAbsoluteCoherenceError"] for s in scenes]),
        "maximumFactorRelativeError": max(s["factorRelativeError"] for s in scenes),
    }
    fir_gate = fir["maximumDiscardedEnergyFraction"] <= 0.01 and fir["independentInputsPowerRmsDbMean"] <= 0.5
    eligible = fir_gate and all(chosen["groups"][g]["gates"][gate]
                               for g in ("selection", "validation") for gate in chosen["groups"][g]["gates"])
    manifest = Path(data["manifest"])
    receipt = {
        "baseline": baseline,
        "scope": data["scope"],
        "sceneCount": len(scenes),
        "nativeMonoComparisons": len(scenes) * len(candidates),
        "fixedAdditionalFilterDelayMs": data["extraFilterDelaySamples"] / 48.0,
        "filterTapsPerPath": data["filterTaps"],
        "baselineMetrics": baseline_metrics,
        "finiteFilterRealization": fir,
        "variants": results,
        "chosenOnSelectionDirections": chosen["delays"],
        "eligibleForStaticAuditionUnderDeclaredGates": eligible,
        "productionEnabled": False,
        "movingObjectsAndHeadTrackingVerified": False,
        "deviceListeningVerified": False,
        "rawSha256": hashlib.sha256(raw.read_bytes()).hexdigest(),
        "testSourceSha256": hashlib.sha256((repo / "apps/native-renderer/src/object_extent_experiment.rs").read_bytes()).hexdigest(),
        "manifestSha256": hashlib.sha256(manifest.read_bytes()).hexdigest(),
    }
    (directory / "summary.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(receipt, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    summarize(Path(__file__).resolve().parents[1], args.output.resolve())
