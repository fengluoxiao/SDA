"""Offline native spatial investigation. Requires numpy/scipy for prepare.

prepare rebuilds eight independent mirror-preserving measurement hulls; it
copies no HRIR or programme PCM. Run the explicitly ignored Rust audit tests
with SDA_LITERATURE_AUDIT_DIR pointing at the output directory, then summarize.
This script is never imported by playback or package-only workflows.
"""
import argparse
import hashlib
import json
import subprocess
from pathlib import Path


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def prepare(repo, out):
    import numpy as np
    from scipy.spatial import ConvexHull

    manifest = repo / "assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json"
    data = json.loads(manifest.read_text(encoding="utf-8"))
    points = data["positions"]
    assert len(points) == 542 and data["measuredResponseVersion"] == 3 and data["sampleRate"] == 48000
    groups = sorted({(abs(p["azimuth"]), p["elevation"]) for p in points})
    assignment = {g: i % 8 for i, g in enumerate(groups)}
    xyz = np.array([[-np.sin(np.deg2rad(p["azimuth"])) * np.cos(np.deg2rad(p["elevation"])),
                     np.cos(np.deg2rad(p["azimuth"])) * np.cos(np.deg2rad(p["elevation"])),
                     np.sin(np.deg2rad(p["elevation"]))] for p in points])
    folds = []
    for f in range(8):
        test = [i for i, p in enumerate(points) if assignment[(abs(p["azimuth"]), p["elevation"])] == f]
        training = [i for i in range(len(points)) if i not in test]
        p = xyz[training]
        assert np.min(np.sum((xyz[test, None, :] - p[None, :, :]) ** 2, axis=2)) > 1e-16, "geometrically equivalent held-out direction leaked"
        hull = ConvexHull(p)
        assert np.max(hull.equations[:, 3]) < 0, "retained hull must enclose origin"
        faces = []
        for indices in sorted(tuple(sorted(map(int, face))) for face in hull.simplices):
            inverse = np.linalg.inv(p[list(indices)].T)
            faces.append({"indices": indices, "inverse": inverse.tolist()})
        grid = out / f"fold-{f}-triangles.json"
        write(grid, {"positions": [{"azimuth": points[i]["azimuth"], "elevation": points[i]["elevation"]}
                                  for i in training], "faces": faces})
        folds.append({"training": training, "test": test, "triangles": str(grid)})
    assert sorted(i for f in folds for i in f["test"]) == list(range(542))
    source_hashes = {"hrtf-set.json": hashlib.sha256(manifest.read_bytes()).hexdigest()}
    for p in points:
        source_hashes[p["dry"]] = hashlib.sha256((manifest.parent / p["dry"]).read_bytes()).hexdigest()
    write(out / "holdout-plan.json", {
        "manifest": str(manifest), "folds": folds,
        "baseline": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip(),
        "sourceHashes": source_hashes,
        "scope": "Eight geometry-only folds, mirrored directions removed together; all 542 directions evaluated once. No held-out HRIR enters a training grid or its pairwise alignment. Polar caps classified separately."
    })
    print(json.dumps({"folds": len(folds), "heldOut": sum(len(f["test"]) for f in folds),
                      "retainedCounts": [len(f["training"]) for f in folds]}))


def percentile(values, q):
    v = sorted(values)
    if not v:
        return None
    x = (len(v) - 1) * q
    a = int(x)
    return v[a] + (v[min(a + 1, len(v) - 1)] - v[a]) * (x - a)


def summarize(out):
    plan = json.loads((out / "holdout-plan.json").read_text(encoding="utf-8"))
    root = Path(plan["manifest"]).parent
    for name, expected in plan["sourceHashes"].items():
        assert hashlib.sha256((root / name).read_bytes()).hexdigest() == expected, name
    holdout = json.loads((out / "holdout.json").read_text(encoding="utf-8"))
    assert len(holdout["directions"]) == 542
    groups = {}
    for name, predicate in [
        ("all", lambda r: True), ("front", lambda r: abs(r["azimuth"]) < 90),
        ("rear", lambda r: abs(r["azimuth"]) >= 90),
        ("upper", lambda r: r["elevation"] > 0), ("lower", lambda r: r["elevation"] < 0),
        ("removed_polar_cap", lambda r: r["outsideRetainedElevation"]),
        ("within_retained_elevation", lambda r: not r["outsideRetainedElevation"]),
    ]:
        selected = [r for r in holdout["directions"] if predicate(r)]
        methods = {}
        for method in ["current", "nearest"]:
            rows = [(r, r[method]) for r in selected]
            methods[method] = {"count": len(rows)}
            for metric in ["highSdDb", "midSdDb", "lowSdDb", "itdErrorUs", "complexRelativeError", "ildErrorDb"]:
                values = [abs(m[metric]) for _, m in rows]
                worst = max(rows, key=lambda x: abs(x[1][metric])) if rows else None
                methods[method][metric] = {
                    "meanAbsolute": sum(values) / len(values) if values else None,
                    "p95Absolute": percentile(values, .95), "maximumAbsolute": max(values) if values else None,
                    "worstDirection": [worst[0]["azimuth"], worst[0]["elevation"]] if worst else None}
        groups[name] = methods
    result = {"scope": holdout["scope"], "groups": groups,
              "pose": json.loads((out / "pose.json").read_text(encoding="utf-8")),
              "field": json.loads((out / "field.json").read_text(encoding="utf-8")),
              "programmePcmPersisted": False, "deviceListeningVerified": False}
    assert len(result["pose"]["cases"]) == 18
    assert all("heldDirectionRelativeError" in x for x in result["pose"]["cases"])
    assert len(result["field"]["cases"]) == 324
    result["measurementIdentityVerified"] = True
    write(out / "summary.json", result)
    print(json.dumps({"holdoutDirections": len(holdout["directions"]),
                      "poseCases": len(result["pose"]["cases"]),
                      "fieldCases": len(result["field"]["cases"]),
                      "currentHighSdDb": groups["all"]["current"]["highSdDb"],
                      "nearestHighSdDb": groups["all"]["nearest"]["highSdDb"]}, ensure_ascii=False))


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("mode", choices=["prepare", "summarize"])
    ap.add_argument("output", type=Path)
    args = ap.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    (prepare(Path(__file__).resolve().parents[1], args.output.resolve())
     if args.mode == "prepare" else summarize(args.output.resolve()))
