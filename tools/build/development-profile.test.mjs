// Verify the development entry points and explicit distribution profile override.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { accessSync, constants, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = fileURLToPath(new URL("../../", import.meta.url));

test("the revision follows the checkout and build overrides without leaking into public releases", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "capy-revision-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, "Cargo.toml"), `[package]
name = "revision-check"
version = "0.0.0"
edition = "2024"
[[bin]]
name = "revision-check"
path = "main.rs"
[dependencies]
layer-build-info = { path = ${JSON.stringify(join(root, "crates/layer-build-info"))} }
`);
  writeFileSync(join(dir, "main.rs"), 'fn main() { print!("{}|{}|{}", layer_build_info::VERSION, layer_build_info::beta_version(), layer_build_info::revision()) }');
  const env = { ...process.env, CARGO_TARGET_DIR: join(dir, "target") };
  delete env.CAPY_SOURCE_REVISION;
  delete env.CAPY_PUBLIC_RELEASE;
  delete env.CAPY_BETA_VERSION;
  const packageVersion = readFileSync(join(root, "Cargo.toml"), "utf8").match(/^version = "([^"]+)"$/m)[1];
  function runBuild(overrides) {
    return spawnSync("cargo", ["run", "--offline", "--quiet"], {
      cwd: dir, env: { ...env, ...overrides }, encoding: "utf8",
    });
  }
  function info(overrides) {
    const result = runBuild(overrides);
    assert.equal(result.status, 0, result.stderr);
    const [version, beta, revision] = result.stdout.split("|");
    return { version, beta, revision };
  }
  const checkout = spawnSync("sh", [join(root, "tools/build/source-revision.sh")], { encoding: "utf8" });
  assert.equal(checkout.status, 0, checkout.stderr);
  assert.deepEqual(info({}), { version: packageVersion, beta: "", revision: checkout.stdout.trim() });
  assert.deepEqual(info({ CAPY_SOURCE_REVISION: "123456789*" }), { version: packageVersion, beta: "", revision: "123456789*" });
  assert.deepEqual(info({ CAPY_SOURCE_REVISION: "123456789*", CAPY_PUBLIC_RELEASE: "true" }), { version: packageVersion, beta: "", revision: "" });
  const betaLabel = `${packageVersion}-beta.37`;
  assert.deepEqual(info({ CAPY_SOURCE_REVISION: "123456789*", CAPY_BETA_VERSION: betaLabel }), { version: betaLabel, beta: betaLabel, revision: "" });
  assert.deepEqual(info({ CAPY_PUBLIC_RELEASE: "true", CAPY_BETA_VERSION: betaLabel }), { version: betaLabel, beta: betaLabel, revision: "" });
  for (const bad of [`${packageVersion}-beta.0`, `${packageVersion}-beta.990`, "9.9.9-beta.1", `${packageVersion}-alpha.1`]) {
    const failed = runBuild({ CAPY_BETA_VERSION: bad });
    assert.notEqual(failed.status, 0, `expected invalid CAPY_BETA_VERSION ${bad} to fail`);
  }
  assert.deepEqual(info({}), { version: packageVersion, beta: "", revision: checkout.stdout.trim() });
});

let defaultLinuxTarget;
try {
  accessSync("/mnt/localssd", constants.W_OK);
  if (statSync("/mnt/localssd").isDirectory()) {
    defaultLinuxTarget = `/mnt/localssd/${basename(root)}-target`;
  }
} catch (error) {
  if (!["ENOENT", "EACCES", "EROFS"].includes(error.code)) throw error;
}
for (const {name, target, profile, args = [], display, socket, sessionDisplay, sockets = [], expectedDisplay} of [
  {name: "recover session display", sessionDisplay: "wayland-1", sockets: ["wayland-0", "wayland-1"], expectedDisplay: "wayland-1"},
  {name: "preserve explicit display and build overrides", target: "custom target", profile: "dev",
    args: ["--window-size=412x891", "a drawing.capy"], display: "private-display", sessionDisplay: "wayland-1",
    sockets: ["wayland-1"], expectedDisplay: "private-display"},
  {name: "use default socket without a session manager", sockets: ["wayland-0"], expectedDisplay: "wayland-0"},
  {name: "preserve inherited socket", socket: "3", sessionDisplay: "wayland-1", sockets: ["wayland-1"]},
  {name: "no Wayland socket", sessionDisplay: "wayland-1"},
]) {
  test(`linux: ${name}`, (t) => {
    const bin = mkdtempSync(join(tmpdir(), "capy-profile-"));
    t.after(() => rmSync(bin, { recursive: true, force: true }));
    const log = join(bin, "command.json");
    const editor = join(bin, "test editor");
    writeFileSync(editor, `#!${process.execPath}
console.log(JSON.stringify({args: process.argv.slice(2), display: process.env.WAYLAND_DISPLAY, socket: process.env.WAYLAND_SOCKET}));
`, { mode: 0o755 });
    writeFileSync(join(bin, "cargo"), `#!${process.execPath}
require("node:fs").writeFileSync(process.env.COMMAND_LOG,
  JSON.stringify({ args: process.argv.slice(2), cwd: process.cwd(), target: process.env.CARGO_TARGET_DIR }), { flag: "wx" });
for (const [name, executable] of [["layer-linux-gpu", ${JSON.stringify(editor)}], ["capy-photo-reader", "helper"]]) {
  console.log(JSON.stringify({ reason: "compiler-artifact", target: { name }, executable }));
}
console.log(JSON.stringify({ reason: "build-finished", success: true }));
`, { mode: 0o755 });
    writeFileSync(join(bin, "systemctl"), `#!/bin/sh
${sessionDisplay ? `printf '%s\\n' 'WAYLAND_DISPLAY=${sessionDisplay}'` : "exit 1"}
`, { mode: 0o755 });
    for (const name of sockets) {
      const result = spawnSync("python3", ["-c", "import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])", join(bin, name)], { encoding: "utf8" });
      assert.equal(result.status, 0, result.stderr);
    }
    const env = { ...process.env, PATH: `${bin}:/usr/bin:/bin`, COMMAND_LOG: log, XDG_RUNTIME_DIR: bin };
    delete env.CARGO_TARGET_DIR;
    delete env.CAPY_RUST_PROFILE;
    delete env.WAYLAND_DISPLAY;
    delete env.WAYLAND_SOCKET;
    if (target) env.CARGO_TARGET_DIR = target;
    if (profile) env.CAPY_RUST_PROFILE = profile;
    if (display) env.WAYLAND_DISPLAY = display;
    if (socket) env.WAYLAND_SOCKET = socket;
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
    assert.deepEqual(JSON.parse(result.stdout), {args, ...(expectedDisplay ? {display: expectedDisplay} : {}), ...(socket ? {socket} : {})});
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
