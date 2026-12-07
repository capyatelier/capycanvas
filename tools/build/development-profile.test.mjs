// Verify the development entry points and explicit distribution profile override.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));
for (const [platform, profile, explicit, expected] of [
  ["web", "", "", "dev-perf"],
  ["web", "release", "", "release"],
  ["web", "dev-perf", "web-release", "web-release"],
  ["web", "dev", "", "dev"],
]) {
  test(`${platform}: env=${profile || "unset"}, explicit=${explicit || "unset"}`, (t) => {
    const bin = mkdtempSync(join(tmpdir(), "capy-profile-"));
    t.after(() => rmSync(bin, { recursive: true, force: true }));
    const log = join(bin, "commands.jsonl");
    for (const tool of ["bash", "cargo", "wasm-bindgen", "python3", "cp", "awk"]) {
      writeFileSync(join(bin, tool), `#!${process.execPath}
require("node:fs").appendFileSync(process.env.COMMAND_LOG,
  JSON.stringify([${JSON.stringify(tool)}, ...process.argv.slice(2)]) + "\\n");
`, { mode: 0o755 });
    }
    const site = join(bin, "custom site");
    const args = explicit ? [site, explicit] : [site];
    const result = spawnSync("/bin/bash", [join(root, "apps/layer-web-gpu/build.sh"), ...args], {
      cwd: bin,
      env: { ...process.env, PATH: `${bin}:/usr/bin:/bin`, CAPY_RUST_PROFILE: profile,
        LAYER_WASM_BINDGEN: join(bin, "wasm-bindgen"), CARGO_TARGET_DIR: "custom target", COMMAND_LOG: log },
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    const commands = readFileSync(log, "utf8").trim().split("\n").map(JSON.parse);
    assert.deepEqual(commands[0], ["cargo", "build", "--locked", "--profile", expected, "-p", "layer-web-gpu", "--target", "wasm32-unknown-unknown"]);
    assert.deepEqual(commands[1], ["wasm-bindgen", "--target", "web", "--no-typescript", "--out-dir",
      `${site}/pkg`,
      `custom target/wasm32-unknown-unknown/${expected === "dev" ? "debug" : expected}/layer_web_gpu.wasm`]);
  });
}
