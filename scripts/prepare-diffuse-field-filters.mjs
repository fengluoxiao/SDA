import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { validateDiffuseFieldFilter } from "./stage-shared-render-experiment.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export function isPublisherEqualized(manifest) {
  const declared = manifest.processing?.diffuseField;
  return (
    declared?.state === "publisher-equalized" ||
    (!declared && manifest.source?.name?.includes("SADIE II"))
  );
}

function main() {
  const requested = process.argv.slice(2);
  const paths = (
    requested.length
      ? requested
      : [
          "assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json",
          "assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json",
        ]
  ).map((path) => resolve(root, path));

  const pending = paths.filter((path) => {
    const manifest = JSON.parse(readFileSync(path, "utf8"));
    if (isPublisherEqualized(manifest)) {
      console.log(`skip publisher-equalized ${path}`);
      return false;
    }
    return true;
  });

  if (pending.length) {
    const result = spawnSync(
      process.env.CARGO ?? "cargo",
      [
        "run",
        "--quiet",
        "--locked",
        "--manifest-path",
        resolve(root, "apps/native-renderer/Cargo.toml"),
        "--no-default-features",
        "--example",
        "prepare_diffuse_field_filter",
        "--",
        "--print",
        ...pending,
      ],
      { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
    if (result.error) throw result.error;
    if (result.status !== 0) {
      process.stderr.write(result.stderr || result.stdout || "");
      process.exit(result.status ?? 1);
    }
    const lines = result.stdout.trim().split(/\r?\n/).filter(Boolean);
    if (lines.length !== pending.length) {
      throw new Error(
        `expected ${pending.length} precomputed filters, received ${lines.length}`,
      );
    }
    for (let index = 0; index < pending.length; index++) {
      const path = pending[index];
      const manifest = JSON.parse(readFileSync(path, "utf8"));
      manifest.processing ??= {};
      manifest.processing.diffuseField ??= {
        state: "unverified",
        preparation: "none",
        method: null,
        perEar: true,
      };
      manifest.processing.diffuseField.preparation = "sda-hdf-dtf-v2";
      manifest.processing.diffuseField.method = "sda-hdf-dtf-v2";
      manifest.processing.diffuseField.perEar = true;
      manifest.processing.diffuseFieldFilter = JSON.parse(lines[index]);
      validateDiffuseFieldFilter(manifest, {
        requireUnverified: false,
        expectedSampleRate: manifest.sampleRate,
      });
      writeFileSync(path, `${JSON.stringify(manifest, null, 2)}\n`);
      console.log(`prepared ${path}`);
    }
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
