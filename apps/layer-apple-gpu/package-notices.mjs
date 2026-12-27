// Build-time notices for the Rust code actually linked into an Apple app.
import { execFileSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { writeTargetPackagedFiles } from "../../tools/build/packaged-files.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const [manifest, packagedOutput, ...targets] = process.argv.slice(2);
if (!manifest || !packagedOutput || !targets.length) throw new Error("Usage: node package-notices.mjs CARGO_TOML PACKAGED_OUTPUT TARGET...");
const licensing = JSON.parse(execFileSync(process.env.LAYER_CARGO_ABOUT || "cargo-about", [
  "generate", "--locked", "--fail", "--manifest-path", resolve(manifest),
  "--config", join(root, "tools/build/about.toml"), ...targets.flatMap(target => ["--target", target]),
  "--format", "json",
], { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"] }));
const sysroot = execFileSync("rustc", ["--print", "sysroot"], { encoding: "utf8" }).trim();
const rustVersion = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^release: (.+)$/m)?.[1] || null;
const rustNotices = join(sysroot, "share/doc/rust/COPYRIGHT-library.html");
writeTargetPackagedFiles({
  root,
  outputDir: resolve(packagedOutput),
  licensing,
  rustNoticesPath: rustNotices,
  rustVersion,
});
