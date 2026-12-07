"""Summarize the explicit offline interpolation experiment; never used by playback."""
import argparse
import json
from pathlib import Path


def mean(values):
    return sum(values) / len(values)


def percentile(values, q=.95):
    v = sorted(values)
    x = (len(v) - 1) * q
    i = int(x)
    return v[i] + (v[min(i + 1, len(v) - 1)] - v[i]) * (x - i)


def summarize(folder):
    result = {"scope": "Parameter selection uses folds 0-3; folds 4-7 are evaluated separately. This report does not enable a production policy.", "experiments": {}}
    for file in ["spectral-candidates.json", "geometric-candidates.json"]:
        rows = json.loads((folder / file).read_text(encoding="utf-8"))["directions"]
        assert len(rows) == 542 and len({r["index"] for r in rows}) == 542
        variants = []
        for j, first in enumerate(rows[0]["variants"]):
            candidate = {"method": first["method"], "amount": first.get("amount"), "splits": {}}
            for name, predicate in [("selection", lambda r: r["fold"] < 4),
                                    ("validation", lambda r: r["fold"] >= 4),
                                    ("lowerValidation", lambda r: r["fold"] >= 4 and r["elevation"] < 0)]:
                selected = [r for r in rows if predicate(r)]
                v = [r["variants"][j] for r in selected]
                candidate["splits"][name] = {
                    "count": len(v),
                    "baselineHighSdDb": mean([r["baseline"]["highSdDb"] for r in selected]),
                    "candidateHighSdDb": mean([x["metrics"]["highSdDb"] for x in v]),
                    "baselineItdAbsoluteUs": mean([abs(r["baseline"]["itdErrorUs"]) for r in selected]),
                    "candidateItdAbsoluteUs": mean([abs(x["metrics"]["itdErrorUs"]) for x in v]),
                    "absoluteEnergyChangeP95Db": percentile([abs(x["energyChangeDb"]) for x in v]),
                    "maximumHighSdDb": max(x["metrics"]["highSdDb"] for x in v),
                    "discardedEnergyP95": percentile([x.get("discardedEnergyRatio", 0) for x in v])}
            variants.append(candidate)
        best = min(variants, key=lambda r: r["splits"]["selection"]["candidateHighSdDb"])
        baseline = best["splits"]["selection"]["baselineHighSdDb"]
        result["experiments"][file] = {
            "variants": variants,
            "lowestSelectionHighSd": {"method": best["method"], "amount": best["amount"]}
            if best["splits"]["selection"]["candidateHighSdDb"] < baseline else {"method": "baseline"}}
    (folder / "candidate-summary.json").write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({name: data["lowestSelectionHighSd"] for name, data in result["experiments"].items()}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    summarize(parser.parse_args().directory)
