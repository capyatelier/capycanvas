// Verify the development entry points and explicit distribution profile override.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { accessSync, constants, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));
let defaultLinuxTarget;
try {
  accessSync("/mnt/localssd", constants.W_OK);
  if (statSync("/mnt/localssd").isDirectory()) {
    defaultLinuxTarget = `/mnt/localssd/${basename(root)}-target`;
  }
} catch (error) {
  if (!["ENOENT", "EACCES", "EROFS"].includes(error.code)) throw error;
}
for (const [target, profile, args] of [
  [undefined, undefined, []],
  ["custom target", "dev", ["--window-size=412x891", "a drawing.capy"]],
]) {
  test(`linux: target=${target || "default"}, profile=${profile || "default"}`, (t) => {
    const bin = mkdtempSync(join(tmpdir(), "capy-profile-"));
    t.after(() => rmSync(bin, { recursive: true, force: true }));
    const log = join(bin, "command.json");
    const editor = join(bin, "test editor");
    writeFileSync(editor, `#!${process.execPath}
console.log(JSON.stringify(process.argv.slice(2)));
`, { mode: 0o755 });
    writeFileSync(join(bin, "cargo"), `#!${process.execPath}
require("node:fs").writeFileSync(process.env.COMMAND_LOG,
  JSON.stringify({ args: process.argv.slice(2), cwd: process.cwd(), target: process.env.CARGO_TARGET_DIR }), { flag: "wx" });
for (const [name, executable] of [["layer-linux-gpu", ${JSON.stringify(editor)}], ["capy-photo-reader", "helper"]]) {
  console.log(JSON.stringify({ reason: "compiler-artifact", target: { name }, executable }));
}
console.log(JSON.stringify({ reason: "build-finished", success: true }));
`, { mode: 0o755 });
    const env = { ...process.env, PATH: `${bin}:/usr/bin:/bin`, COMMAND_LOG: log };
    delete env.CARGO_TARGET_DIR;
    delete env.CAPY_RUST_PROFILE;
    if (target) env.CARGO_TARGET_DIR = target;
    if (profile) env.CAPY_RUST_PROFILE = profile;
    const result = spawnSync(join(root, "apps/layer-linux-gpu/run.sh"), args, {
      cwd: bin, env, encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    const command = JSON.parse(readFileSync(log, "utf8"));
    assert.equal(command.cwd, resolve(root));
    assert.equal(command.target, target ?? defaultLinuxTarget);
    assert.deepEqual(command.args, ["build", "--locked", "--profile", profile || "dev-perf",
      "-p", "layer-linux-gpu", "-p", "layer-linux-common", "--bin", "layer-linux-gpu", "--bin", "capy-photo-reader",
      "--message-format=json-render-diagnostics"]);
    assert.deepEqual(JSON.parse(result.stdout), args);
  });
}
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
    for (const tool of ["bash", "cargo", "wasm-bindgen", "python3", "cp"]) {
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
