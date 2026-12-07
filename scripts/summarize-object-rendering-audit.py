"""Summarize the explicitly invoked native object independence investigation.

Reads JSON metrics and HRTF assets only. Never runs during playback or packaging.
"""
import argparse
import hashlib
import json
import math
import subprocess
from pathlib import Path


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def summarize(repo, out):
    raw = out / "native-object-independence.json"
    data = json.loads(raw.read_text(encoding="utf-8"))
    baseline = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    assert data["baseline"] == baseline, "build revision differs from the checked-out baseline; compile with SDA_SOURCE_COMMIT set explicitly"
    assert data["sampleRate"] == 48000 and data["frames"] == 20480
    scenes = data["scenes"]
    expected = {
        (layout, extended, signal)
        for layout in ("7.1.4", "360RA-13")
        for extended in (False, True)
        for signal in ("Independent", "Correlated", "Antiphase")
    }
    layouts = {scene["layout"] for scene in scenes}
    assert layouts == {"7.1.4", "360RA-13"}
    assert len(scenes) == 12
    assert {(s["layout"], s["extended"], s["signal"]) for s in scenes} == expected
    assert all(sum(s["layout"] == layout for s in scenes) == 6 for layout in layouts)
    assert {(s["extended"], s["signal"]) for s in scenes} == {(e, s) for _, e, s in expected}
    errors = []
    relative = []
    peaks = []
    for scene in scenes:
        assert {(v["fast"], v["chunk"]) for v in scene["variants"]} == {
            (False, 173), (True, 1024), (True, 257)
        }
        for variant in scene["variants"]:
            state = variant["state"]
            assert state["clock"] == data["frames"]
            assert (state["sourceMajorBlocks"] > 0) == variant["fast"]
            assert state["peak"] > 1e-6
            assert math.isfinite(state["tailEnergy"]) and state["tailEnergy"] > 1e-20
            peaks.append(state["peak"])
            difference = variant["difference"]
            errors.append(difference["maximumAbsoluteError"])
            relative.append(difference["relativeRmsError"])
    assert all(math.isfinite(v) for v in errors + relative)
    assert max(errors) < 2e-6
    # A relative bound prevents a low-amplitude fixture from trivially passing.
    assert max(relative) < 1e-4
    manifest = Path(data["manifest"])
    assets = json.loads(manifest.read_text(encoding="utf-8"))
    assert len(assets["positions"]) == 542 and assets["sampleRate"] == 48000
    dry = {p["dry"] for p in assets["positions"]}
    asset_hashes = {name: sha256(manifest.parent / name) for name in sorted(dry)}
    receipt = {
        "baselineSourceCommit": data["baseline"],
        "scope": data["scope"],
        "measuredDirections": len(assets["positions"]),
        "layouts": sorted(layouts),
        "sceneCount": len(scenes),
        "independentSumComparisons": len(errors),
        "maximumAbsoluteError": max(errors),
        "maximumRelativeRmsError": max(relative),
        "maximumOutputPeak": max(peaks),
        "reference": "sum of three separate native engine renders, each with one active object",
        "mixers": "general and source-major; different external chunk sizes",
        "outputProtectionAssertedUnityAtEnd": True,
        "rawSha256": sha256(raw),
        "testSourceSha256": sha256(repo / "apps/native-renderer/src/object_independence_tests.rs"),
        "manifestSha256": sha256(manifest),
        "dryAssetHashes": asset_hashes,
        "deviceListeningVerified": False,
        "bitstreamDecoderCompatibilityVerified": False,
        "userAudioReadOrPersisted": False,
    }
    target = out / "summary.json"
    target.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: value for key, value in receipt.items() if key != "dryAssetHashes"}, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    summarize(Path(__file__).resolve().parents[1], args.output.resolve())
