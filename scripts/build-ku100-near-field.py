#!/usr/bin/env python3
"""Build SDA's compact, full-band KU100 near-field residual FIR bank.

Source: Spherical Near-Field (NF) HRIR Compilation of the Neumann KU100,
Zenodo record 4297951. The record declares CC BY 4.0. The SOFA files themselves
still contain the legacy metadata string "CC 3.0 BY-SA"; both are recorded in
the generated manifest so downstream distributions can preserve attribution
and the source-license discrepancy.

The runtime asset contains minimum-phase full-band magnitude corrections for
0.50 m and 0.75 m relative to the 1.00 m layer, at 642 measured directions.
The existing geometry stage remains responsible for proximity level and the
below-500 Hz build-up; this bank adds the measured mid/high spectral and
directional near-field change. Distances below 0.50 m clamp to the closest
measured layer, and distances at or above 1.00 m are exact bypass.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import math
import pathlib
import tempfile
import urllib.request
import zipfile

import h5py
import numpy as np

RECORD_URL = "https://zenodo.org/records/4297951"
ARCHIVE_URL = "https://zenodo.org/api/records/4297951/files/NFHRIR_L2702_SOFA.zip/content"
ARCHIVE_SHA256 = "5f3a4c6df0f0c0bbbce6639f41129a20bc03603d19316db74637f70bfa1ff5f9"
MAGIC = b"SDAKNF01"
DIRECTION_COUNT = 642
TAPS = 32
DISTANCES = (0.5, 0.75)
REFERENCE_DISTANCE = 1.0
SAMPLE_RATE = 48_000
FFT_SIZE = 512
MAX_GAIN_DB = 12.0


def sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def archive_dir(explicit: pathlib.Path | None) -> tuple[pathlib.Path, pathlib.Path]:
    if explicit is not None:
        return explicit, explicit
    work = pathlib.Path(tempfile.mkdtemp(prefix="sda-ku100-near-field-"))
    archive = work / "NFHRIR_L2702_SOFA.zip"
    print(f"Downloading {ARCHIVE_URL}")
    urllib.request.urlretrieve(ARCHIVE_URL, archive)
    actual = sha256(archive)
    if actual != ARCHIVE_SHA256:
        raise SystemExit(f"archive SHA-256 mismatch: {actual}")
    with zipfile.ZipFile(archive) as bundle:
        bundle.extractall(work)
    return work, archive


def load_layer(root: pathlib.Path, distance: str) -> tuple[np.ndarray, np.ndarray]:
    path = root / f"HRIR_L2702_NF{distance}.sofa"
    with h5py.File(path, "r") as sofa:
        sample_rate = float(sofa["Data.SamplingRate"][0])
        if sample_rate != SAMPLE_RATE:
            raise SystemExit(f"unexpected sample rate {sample_rate} in {path}")
        return np.asarray(sofa["Data.IR"][:], dtype=np.float64), np.asarray(
            sofa["SourcePosition"][:], dtype=np.float64
        )


def adm_directions(positions: np.ndarray) -> np.ndarray:
    # SOFA listener view is +X, left/right is +/-Y, up is +Z. SDA ADM uses
    # forward +Y, left -X, up +Z.
    azimuth = np.deg2rad(positions[:, 0])
    elevation = np.deg2rad(positions[:, 1])
    horizontal = np.cos(elevation)
    directions = np.stack(
        [
            -horizontal * np.sin(azimuth),
            horizontal * np.cos(azimuth),
            np.sin(elevation),
        ],
        axis=1,
    )
    return directions / np.linalg.norm(directions, axis=1, keepdims=True)


def farthest_directions(directions: np.ndarray, count: int) -> np.ndarray:
    selected = [int(np.argmax(directions[:, 1]))]
    nearest_dot = np.full(len(directions), -1.0, dtype=np.float64)
    for _ in range(1, count):
        dots = directions @ directions[selected[-1]]
        np.maximum(nearest_dot, dots, out=nearest_dot)
        nearest_dot[selected] = -1.0
        selected.append(int(np.argmax(nearest_dot)))
    return np.asarray(selected, dtype=np.int32)


def minimum_phase(log_gain_db: np.ndarray) -> np.ndarray:
    log_gain = log_gain_db * (math.log(10.0) / 20.0)
    full = np.concatenate([log_gain, log_gain[-2:0:-1]])
    cepstrum = np.fft.ifft(full).real
    folded = np.zeros(FFT_SIZE, dtype=np.float64)
    folded[0] = cepstrum[0]
    folded[1 : FFT_SIZE // 2] = 2.0 * cepstrum[1 : FFT_SIZE // 2]
    folded[FFT_SIZE // 2] = cepstrum[FFT_SIZE // 2]
    return np.fft.ifft(np.exp(np.fft.fft(folded))).real[:TAPS]


def residual_response(
    near: np.ndarray, reference: np.ndarray
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    frequencies = np.fft.rfftfreq(FFT_SIZE, 1.0 / SAMPLE_RATE)
    near_magnitude = np.abs(np.fft.rfft(near, FFT_SIZE))
    reference_magnitude = np.abs(np.fft.rfft(reference, FFT_SIZE))
    gain_db = 20.0 * np.log10(
        (near_magnitude + 1e-12) / (reference_magnitude + 1e-12)
    )
    gain_db = np.clip(gain_db, -MAX_GAIN_DB, MAX_GAIN_DB)
    # Smooth only the measured residual in log-frequency; the broad distance
    # trend remains, while microphone/FFT-bin noise does not become FIR ripple.
    log_grid = np.geomspace(100.0, 24_000.0, 129)
    values = np.interp(log_grid, frequencies, gain_db)
    step_octaves = math.log2(log_grid[-1] / log_grid[0]) / (len(log_grid) - 1)
    sigma = (1.0 / 6.0) / step_octaves
    radius = max(1, int(math.ceil(3.0 * sigma)))
    offsets = np.arange(-radius, radius + 1)
    kernel = np.exp(-0.5 * (offsets / sigma) ** 2)
    kernel /= kernel.sum()
    smoothed = np.convolve(np.pad(values, radius, mode="edge"), kernel, mode="valid")
    gain_db = np.interp(frequencies, log_grid, smoothed)
    taper = np.clip((frequencies - 100.0) / 200.0, 0.0, 1.0)
    taper *= np.clip((23_000.0 - frequencies) / 3_000.0, 0.0, 1.0)
    desired = gain_db * taper
    return minimum_phase(desired), desired, frequencies


def build(sofa_root: pathlib.Path, output: pathlib.Path, manifest: pathlib.Path) -> None:
    ir_by_distance: dict[str, np.ndarray] = {}
    directions: np.ndarray | None = None
    positions_by_distance: dict[str, np.ndarray] = {}
    for label in ("050", "075", "100"):
        ir, positions = load_layer(sofa_root, label)
        ir_by_distance[label] = ir
        positions_by_distance[label] = positions
    reference_positions = positions_by_distance["100"]
    for label, positions in positions_by_distance.items():
        if not np.array_equal(positions[:, :2], reference_positions[:, :2]):
            raise SystemExit(f"direction grid differs in NF{label}")
    directions = adm_directions(reference_positions)
    selected = farthest_directions(directions, DIRECTION_COUNT)
    output_directions = directions[selected].astype("<f4")

    taps = np.empty(
        (DIRECTION_COUNT, len(DISTANCES), 2, TAPS), dtype="<f4"
    )
    reference = ir_by_distance["100"]
    errors = []
    for output_index, source_index in enumerate(selected):
        for distance_index, label in enumerate(("050", "075")):
            near = ir_by_distance[label][source_index]
            baseline = reference[source_index]
            for output_ear in (0, 1):
                # SOFA receiver 1 is +Y (left), receiver 0 is -Y (right).
                source_ear = 1 - output_ear
                filter_taps, expected_db, frequencies = residual_response(
                    near[source_ear], baseline[source_ear]
                )
                taps[output_index, distance_index, output_ear] = filter_taps
                actual_db = 20.0 * np.log10(
                    np.abs(np.fft.rfft(filter_taps, FFT_SIZE)) + 1e-12
                )
                band = (frequencies >= 200.0) & (frequencies <= 20_000.0)
                errors.append(
                    float(np.sqrt(np.mean((actual_db[band] - expected_db[band]) ** 2)))
                )

    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as stream:
        stream.write(MAGIC)
        stream.write(np.asarray([DIRECTION_COUNT, TAPS, len(DISTANCES)], "<u4").tobytes())
        stream.write(np.asarray(DISTANCES, "<f4").tobytes())
        stream.write(output_directions.tobytes())
        stream.write(taps.tobytes())

    record = {
        "schemaVersion": 1,
        "asset": output.name,
        "assetSha256": sha256(output),
        "assetBytes": output.stat().st_size,
        "sampleRate": SAMPLE_RATE,
        "fftSize": FFT_SIZE,
        "directions": DIRECTION_COUNT,
        "taps": TAPS,
        "distancesMetres": list(DISTANCES),
        "referenceDistanceMetres": REFERENCE_DISTANCE,
        "maximumGainDb": MAX_GAIN_DB,
        "filter": "1/6-octave smoothed minimum-phase log-magnitude residual, 100-300 Hz and 20-23 kHz taper",
        "meanRmsSpectralErrorDb": float(np.mean(errors)),
        "maximumRmsSpectralErrorDb": float(np.max(errors)),
        "source": {
            "title": "Spherical Near-Field (NF) HRIR Compilation of the Neumann KU100",
            "recordUrl": RECORD_URL,
            "doi": "10.5281/zenodo.4297951",
            "archiveUrl": ARCHIVE_URL,
            "archiveSha256": ARCHIVE_SHA256,
            "recordLicense": "CC-BY-4.0",
            "sofaEmbeddedLicense": "CC 3.0 BY-SA",
            "attribution": "Johannes M. Arend, Technische Hochschule Köln",
        },
        "notes": [
            "Directions are selected by farthest-point sampling from the measured 2702-direction grid.",
            "The bank corrects mid/high timbre; existing geometry retains proximity level and low-frequency build-up.",
            "Distances below 0.50 m clamp to the 0.50 m layer; 1.00 m and beyond bypass exactly.",
        ],
    }
    manifest.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(
        f"Wrote {output} ({output.stat().st_size} bytes), "
        f"mean spectral error {record['meanRmsSpectralErrorDb']:.3f} dB"
    )


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--sofa-dir", type=pathlib.Path)
    parser.add_argument(
        "--output",
        type=pathlib.Path,
        default=pathlib.Path("apps/native-renderer/assets/near-field/ku100-nf-residual-v1.f32"),
    )
    parser.add_argument(
        "--manifest",
        type=pathlib.Path,
        default=pathlib.Path("apps/native-renderer/assets/near-field/ku100-nf-residual-v1.json"),
    )
    args = parser.parse_args()
    root, _ = archive_dir(args.sofa_dir)
    build(root, args.output, args.manifest)


if __name__ == "__main__":
    main()
