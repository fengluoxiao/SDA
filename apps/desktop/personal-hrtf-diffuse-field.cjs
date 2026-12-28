const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

function candidates() {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const names = [`SdaPrepareDiffuseField${suffix}`, `prepare_diffuse_field_filter${suffix}`];
  return [
    process.env.SDA_DIFFUSE_FIELD_HELPER,
    ...(process.resourcesPath
      ? names.map((name) => path.join(process.resourcesPath, "native-renderer", name))
      : []),
    ...names.map((name) => path.join(__dirname, "native-renderer", name)),
    path.join(
      __dirname,
      "..",
      "native-renderer",
      "target",
      "release",
      "examples",
      `prepare_diffuse_field_filter${suffix}`,
    ),
    path.join(
      __dirname,
      "..",
      "native-renderer",
      "target",
      "debug",
      "examples",
      `prepare_diffuse_field_filter${suffix}`,
    ),
  ].filter(Boolean);
}

function prepare(manifestPath) {
  if (!fs.existsSync(manifestPath)) throw new Error("个人 HRTF 清单不存在");
  const helper = candidates().find((candidate) => fs.existsSync(candidate));
  if (!helper) {
    throw new Error(
      "缺少个人 HRTF 扩散场准备工具 SdaPrepareDiffuseField；请重新构建桌面端",
    );
  }
  const scriptHelper = /\.(?:c|m)?js$/i.test(helper);
  const result = spawnSync(
    scriptHelper ? process.execPath : helper,
    scriptHelper ? [helper, manifestPath] : [manifestPath],
    {
    encoding: "utf8",
    windowsHide: true,
    timeout: 120_000,
    },
  );
  if (result.status !== 0) {
    throw new Error(
      `个人 HRTF 扩散场系数准备失败：${(result.stderr || result.stdout || result.error?.message || "").trim()}`,
    );
  }
}

function ensure(manifestPath) {
  if (!fs.existsSync(manifestPath)) throw new Error("个人 HRTF 清单不存在");
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  const declared = manifest.processing?.diffuseField;
  const publisherEqualized =
    declared?.state === "publisher-equalized" ||
    (!declared && manifest.source?.name?.includes("SADIE II"));
  if (publisherEqualized || manifest.processing?.diffuseFieldFilter) return false;
  prepare(manifestPath);
  return true;
}

module.exports = { prepare, ensure };
