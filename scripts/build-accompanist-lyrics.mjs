import { build } from "esbuild";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { resolve, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const input = resolve(root, process.argv.find(value => value.startsWith("--input="))?.slice(8)
  ?? "scripts/accompanist-lyrics-core/build/compileSync/js/main/productionExecutable/kotlin/sda-accompanist-lyrics.js");
if (!existsSync(input)) throw Error("Build scripts/accompanist-lyrics-core with jsProductionExecutableCompileSync first; see the vendor NOTICE.md.");
const folder = resolve(root, "apps/mobile/src/vendor/accompanist-lyrics-core");
await build({ entryPoints: [input], bundle: true, platform: "neutral", format: "cjs", target: "es2020", minify: true, legalComments: "eof",
  outfile: resolve(folder, "index.js"), banner: { js: "// Accompanist Lyrics Core 0.5.1; Kotlin 2.3.0; kotlinx.serialization 1.10.0. Apache-2.0. See LICENSE.txt and NOTICE.md. Generated; do not edit." } });
const sha = path => createHash("sha256").update(readFileSync(path)).digest("hex");
const inputs = ["scripts/accompanist-lyrics-core/build.gradle.kts", "scripts/accompanist-lyrics-core/settings.gradle.kts", "scripts/accompanist-lyrics-core/src/jsMain/kotlin/SdaLyricsBridge.kt"];
const provenance = {
  schema: 1, library: "com.mocharealm.accompanist:lyrics-core", version: "0.5.1", license: "Apache-2.0",
  repository: "https://github.com/6xingyv/accompanist-lyrics-core", kotlinVersion: "2.3.0", serializationVersion: "1.10.0",
  upstreamKlibSha256: "7d4d171ced2b59c8bd97d68328e860a6ac21555e0f6adb2be452c76596866ed7",
  upstreamSourcesSha256: "c7edc3dbe53aa993b1c17607c1851f40e52ab3b9720a896dd14b3f96ed3b7a74",
  generatedSha256: sha(resolve(folder, "index.js")), bytes: readFileSync(resolve(folder, "index.js")).length,
  inputs: Object.fromEntries(inputs.map(path => [path, sha(resolve(root, path))])),
  rebuildCommand: "gradle -p scripts/accompanist-lyrics-core jsProductionExecutableCompileSync && node scripts/build-accompanist-lyrics.mjs",
};
writeFileSync(resolve(folder, "provenance.json"), JSON.stringify(provenance, null, 2) + "\n");
console.log(`Bundled upstream Lyrics Core ${provenance.version}: ${provenance.bytes} bytes, ${relative(root, folder)}`);
