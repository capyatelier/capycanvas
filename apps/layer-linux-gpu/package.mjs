import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { preparePackageOutput } from "../../tools/build/package-files.mjs";
import { dependencyNotices } from "../../tools/build/dependency-notices.mjs";

const app = dirname(fileURLToPath(import.meta.url)), root = resolve(app, "../..");
if (process.argv.length > 2) throw new Error("Usage: node apps/layer-linux-gpu/package.mjs");
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)?.[1];
const target = process.env.CARGO_BUILD_TARGET || host;
if (!target) throw new Error("Cannot determine the Rust package target");
const about = process.env.LAYER_CARGO_ABOUT || "cargo-about";
const licensing = JSON.parse(execFileSync(about, ["generate", "--locked", "--fail", "--manifest-path", join(app, "Cargo.toml"),
  "--config", join(root, "tools/build/about.toml"), "--target", target, "--format", "json"],
  { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"] }));
const output = join(root, "dist/capycanvas-linux"), marker = preparePackageOutput(output);
const flags = [...(process.env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") || process.env.RUSTFLAGS?.split(/\s+/).filter(Boolean) || []),
  `--remap-path-prefix=${homedir()}=/build-home`, `--remap-path-prefix=${root}=/capycanvas`];
const records = execFileSync("cargo", ["build", "--locked", "--release", "-p", "layer-linux-gpu", "-p", "layer-linux-common",
  "--bin", "layer-linux-gpu", "--bin", "capy-photo-reader", "--features", "layer-linux-gpu/release-identity",
  "--message-format=json-render-diagnostics"], {
  cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"],
  env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join("\x1f") },
}).trim().split("\n").map(line => JSON.parse(line));
const executable = name => records.find(r => r.reason === "compiler-artifact" && r.target.name === name && r.executable)?.executable;
const binary = executable("layer-linux-gpu"), decoder = executable("capy-photo-reader");
const generated = records.find(r => r.reason === "build-script-executed" && r.package_id.includes("/layer-linux-gpu#"))?.out_dir;
if (!binary || !decoder || !generated) throw new Error("Cargo did not report the native binaries and icon");
const files = [
  [binary, "bin/capycanvas"],
  [decoder, "bin/capy-photo-reader"],
  [join(app, "art.capycanvas.CapyCanvas.desktop"), "share/applications/art.capycanvas.CapyCanvas.desktop"],
  [join(app, "art.capycanvas.CapyCanvas.xml"), "share/mime/packages/art.capycanvas.CapyCanvas.xml"],
  [join(app, "art.capycanvas.CapyCanvas.metainfo.xml"), "share/metainfo/art.capycanvas.CapyCanvas.metainfo.xml"],
  [join(generated, "art.capycanvas.CapyCanvas.svg"), "share/icons/hicolor/scalable/apps/art.capycanvas.CapyCanvas.svg"],
  ...readdirSync(join(root, "assets/filters")).filter(name => /\.(json|wgsl)$/.test(name))
    .map(name => [join(root, "assets/filters", name), `share/capycanvas/filters/${name}`]),
  ...["LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "BRANDING.md", "THIRD_PARTY_NOTICES.md"].map(name => [join(root, name), `share/doc/capycanvas/${name}`]),
];
for (const [source, relative] of files) { const path = join(output, relative); mkdirSync(dirname(path), { recursive: true }); cpSync(source, path); }
const docs = join(output, "share/doc/capycanvas");
writeFileSync(join(docs, "dependency-licenses.html"), '<!doctype html><meta charset="utf-8"><title>Rust dependency licenses</title>'
  + '<style>body{max-width:70rem;margin:2rem auto;font:16px system-ui}pre{white-space:pre-wrap}</style>'
  + '<h1>Rust dependency licenses</h1>' + dependencyNotices(licensing.licenses));
const sysroot = execFileSync("rustc", ["--print", "sysroot"], { encoding: "utf8" }).trim();
const rustNotices = [join(sysroot, "share/doc/rust/COPYRIGHT.html"), join(sysroot, "share/licenses/rust/COPYRIGHT.html.rustc")].find(existsSync);
if (!rustNotices) throw new Error(`Rust toolchain copyright notice not found under ${sysroot}`);
cpSync(rustNotices, join(docs, "rust-toolchain-notices.html"));
for (const name of ["capycanvas", "capy-photo-reader"]) execFileSync("strip", ["--strip-debug", join(output, "bin", name)]);
execFileSync("desktop-file-validate", [join(output, "share/applications/art.capycanvas.CapyCanvas.desktop")]);
writeFileSync(marker, "Generated Capy Canvas native package\n");
console.log(`Native package: ${output}\nRun: ${join(output, "bin/capycanvas")}`);
