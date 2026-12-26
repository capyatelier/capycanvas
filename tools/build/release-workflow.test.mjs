import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { publishBetaDownloads, renderIndexHtml } from "./publish_beta_downloads.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const workflow = name => readFileSync(root + `.github/workflows/${name}.yml`, "utf8").replace(/\r\n/g, "\n");
const release = workflow("release");
const beta = workflow("beta");
const checks = workflow("release-checks");
const ci = workflow("ci");
const job = (source, name) => source.match(new RegExp(`^  ${name}:\\n([\\s\\S]*?)(?=^  [\\w-]+:|$(?![\\s\\S]))`, "m"))?.[1];
const evalExpr = (expression, ctx) => Function(
  "github", "inputs", "needs", "always", "cancelled", "contains",
  `return (${expression.replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/\bneeds\.([a-z0-9-]+)\./g, 'needs["$1"].')});`,
)(
  ctx.github ?? {},
  ctx.inputs ?? {},
  ctx.needs ?? {},
  () => true,
  () => Boolean(ctx.cancelled),
  (haystack, needle) => String(haystack).includes(String(needle)),
);
const signed = release.match(/^  SIGNED: (.+)$/m)?.[1];
const publicRelease = release.match(/^  CAPY_PUBLIC_RELEASE: (.+)$/m)?.[1];
const platforms = ["web", "flatpak", "android", "windows", "apple"];

test("Android release bundles build the ctk app under the released identity for both 64-bit ABIs", () => {
  const android = job(release, "android");
  assert.match(android, /rustup toolchain install .* --target aarch64-linux-android --target x86_64-linux-android\n/);
  assert.match(android, /:gpu:bundleRelease -PcapyAbi=arm64-v8a,x86_64 -PcapyReleaseIdentity -PcapyVersionCode=\$\{\{ needs\.version\.outputs\.build_number \}\} -PcapyVersionName=\$\{\{ needs\.version\.outputs\.label \}\}\n/);
});

test("only tag pushes and tag dispatches with publish=true sign, and only release tag pushes make a GitHub Release", () => {
  const releaseGate = job(release, "release").match(/^    if: (.+)$/m)[1];
  for (const event of ["workflow_dispatch", "push", "pull_request"])
    for (const ref of ["branch", "tag"])
      for (const publish of [false, true])
        for (const isBeta of [false, true]) {
          const expectedSigned = ref === "tag" && (event === "push" || (event === "workflow_dispatch" && publish));
          const ctx = {
            github: { event_name: event, ref_type: ref, ref_name: isBeta ? "v1.2.0-beta.1" : "v1.2.0" },
            inputs: { publish },
            needs: { version: { outputs: { beta: String(isBeta), publish: String(expectedSigned) } }, summary: { result: "success" } },
          };
          assert.equal(evalExpr(signed, ctx), expectedSigned, `${event}/${ref}/publish=${publish}/beta=${isBeta}: signing`);
          assert.equal(evalExpr(publicRelease, ctx), expectedSigned, `${event}/${ref}/publish=${publish}/beta=${isBeta}: public`);
          const expectedGitHubRelease = event === "push" && ref === "tag" && !isBeta;
          assert.equal(evalExpr(releaseGate, ctx), expectedGitHubRelease, `${event}/${ref}/publish=${publish}/beta=${isBeta}: release`);
        }
});

test("stores wait for every selected build on releases and only their own build on betas", () => {
  for (const name of platforms) assert.match(job(release, name), /^    needs: version$/m);
  for (const name of ["android-publish", "apple-publish"]) {
    const needs = job(release, name).match(/^    needs: \[(.+)\]$/m)[1].split(", ");
    for (const prerequisite of platforms) assert.ok(needs.includes(prerequisite), `${name}: ${prerequisite}`);
    assert.ok(!needs.includes("checks"), `${name}: checks`);
  }
  const androidGate = job(release, "android-publish").match(/^    if: (.+)$/m)[1];
  const appleGate = job(release, "apple-publish").match(/^    if: (.+)$/m)[1];
  const downloadsGate = job(release, "beta-downloads").match(/^    if: (.+)$/m)[1];
  const baseNeeds = (overrides = {}) => ({
    version: { outputs: { publish: "true", beta: "false", has_android: "true", has_apple_store: "true", has_windows: "false", ...overrides.outputs } },
    web: { result: "success" },
    flatpak: { result: "success" },
    android: { result: "success" },
    windows: { result: "success" },
    apple: { result: "success" },
    "android-publish": { result: "success" },
    ...overrides.jobs,
  });

  assert.equal(evalExpr(androidGate, { needs: baseNeeds() }), true, "full release");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ jobs: { windows: { result: "failure" } } }) }), false, "release blocked by failed sibling");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ jobs: { web: { result: "skipped" }, flatpak: { result: "skipped" }, windows: { result: "skipped" }, apple: { result: "skipped" } } }) }), true, "partial release");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ outputs: { beta: "true" }, jobs: { apple: { result: "failure" }, web: { result: "skipped" }, flatpak: { result: "skipped" }, windows: { result: "skipped" } } }) }), true, "beta publishes android even when apple failed");
  assert.equal(evalExpr(appleGate, { needs: baseNeeds({ outputs: { beta: "true" }, jobs: { android: { result: "failure" }, web: { result: "skipped" }, flatpak: { result: "skipped" }, windows: { result: "skipped" } } }) }), true, "beta publishes apple even when android failed");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ outputs: { publish: "false" } }) }), false, "dry run never publishes");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds(), cancelled: true }), false, "cancelled never publishes");

  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true" }, jobs: { windows: { result: "skipped" } } }) }), true, "android beta publishes downloads page");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "false" } }) }), false, "release skips beta-downloads");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_android: "false", has_windows: "true" }, jobs: { "android-publish": { result: "skipped" }, windows: { result: "success" } } }) }), true, "windows beta publishes downloads page");
  assert.match(job(release, "release"), /^    needs: \[version, summary\]$/m);
});

test("a failed store upload never skips the GitHub Release once the package gate passes", () => {
  const gate = job(release, "release").match(/^    if: (.+)$/m)[1];
  assert.match(gate, /!cancelled\(\)/, "an explicit status check replaces GitHub's implicit success() over every upstream job");
  const ctx = (summary, cancelled = false) => ({
    github: { event_name: "push", ref_type: "tag" },
    needs: { version: { outputs: { beta: "false" } }, summary: { result: summary } },
    cancelled,
  });
  assert.equal(evalExpr(gate, ctx("success")), true);
  for (const summary of ["failure", "cancelled", "skipped"]) assert.equal(evalExpr(gate, ctx(summary)), false, summary);
  assert.equal(evalExpr(gate, ctx("success", true)), false, "cancelled run");
  assert.match(job(release, "summary"), /^    needs: \[.*android-publish, apple-publish, beta-downloads, flatpak-beta-publish\]$/m);
});

test("a release or beta tag may sit on main or on its release branch", () => {
  for (const [gate, variable] of [[job(release, "version"), "VERSION"], [job(workflow("android-promote"), "promote"), "version"]]) {
    assert.match(gate, new RegExp(`branch="v\\$\\{${variable}%\\.\\*\\}"`));
    assert.match(gate, /for base in main "\$branch"; do/);
    assert.match(gate, /compare\/\$base\.\.\.\$GITHUB_SHA/);
  }
  assert.match(job(workflow("android-promote"), "promote"), /"v\$version-beta\."\*/);
});

test("betas skip the saved-data fixture gate while releases enforce it", () => {
  const versionJob = job(release, "version");
  const step = versionJob.split("      - name: Require saved-data fixtures\n")[1];
  assert.match(step, /^        if: env\.SIGNED == 'true' && steps\.version\.outputs\.beta != 'true'\n/);
  const script = step.split("        run: |\n")[1].split("\n").filter(line => line.startsWith("          ") || !line.trim()).map(line => line.slice(10)).join("\n");
  const repo = mkdtempSync(join(tmpdir(), "capy-fixtures-"));
  const git = (...args) => assert.equal(spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd: repo }).status, 0, args.join(" "));
  const fixtures = version => { for (const crate of ["layer-workspace", "layer-core", "layer-ui", "layer-host"]) for (const dir of [version, `expected/${version}`]) { mkdirSync(join(repo, `crates/${crate}/tests/compat/${dir}`), { recursive: true }); writeFileSync(join(repo, `crates/${crate}/tests/compat/${dir}/data`), version); } };
  const change = (path, text) => { mkdirSync(dirname(join(repo, path)), { recursive: true }); writeFileSync(join(repo, path), text); git("add", "-A"); git("commit", "-qm", path); };
  const run = version => spawnSync("bash", ["-c", script], { cwd: repo, env: { ...process.env, VERSION: version }, encoding: "utf8" }).status;
  try {
    git("init", "-q");
    fixtures("1.1.0"); change("crates/layer-render-wgpu/src/lib.rs", "a"); git("tag", "v1.1.0");
    change("crates/layer-render-wgpu/src/lib.rs", "b");
    assert.equal(run("1.1.1"), 0, "renderer-only patch");
    git("tag", "v1.1.1");
    assert.equal(run("1.1.2"), 0, "second renderer-only patch");
    change("crates/layer-ui/src/settings.rs", "c");
    assert.equal(run("1.1.2"), 1, "patch that changes a saved-data crate");
    fixtures("1.1.2"); git("add", "-A"); git("commit", "-qm", "fixtures");
    assert.equal(run("1.1.2"), 0, "patch with its own fixtures");
    assert.equal(run("1.2.0"), 1, "minor release without fixtures");
  } finally { rmSync(repo, { recursive: true, force: true }); }
});

test("Push beta validates before tagging, serializes tag creation, and dispatches with publish=true", () => {
  assert.match(beta, /^concurrency:\n  group: push-beta\n  cancel-in-progress: false$/m);
  assert.match(beta, /^permissions:\n  contents: write\n  actions: write$/m);
  const push = job(beta, "push");
  const prepareIndex = push.indexOf("- id: prepare");
  const tagIndex = push.indexOf("- name: Create and push annotated beta tag");
  const dispatchIndex = push.indexOf("- name: Dispatch release workflow");
  assert.ok(prepareIndex >= 0 && prepareIndex < tagIndex && tagIndex < dispatchIndex);
  assert.match(push, /git ls-remote --tags origin "refs\/tags\/v\$version-beta\.\*" \| python3 tools\/build\/build_number\.py next-beta "\$version"/);
  assert.doesNotMatch(push, /git ls-remote.*<<['"]?PY/);
  assert.match(push, /gh workflow run release\.yml --ref "\$TAG" -f publish=true -f platforms="\$PLATFORMS"/);
});

test("private archives and reports never enter GitHub Release assets", () => {
  assert.match(job(release, "release"), /pattern: '\*-package'/);
  assert.match(job(release, "apple"), /platform: \$\{\{ fromJSON\(needs\.version\.outputs\.apple_platforms\) \}\}/);
  assert.match(job(release, "apple"), /name: \$\{\{ matrix.platform \}\}-archive/);
  assert.match(job(release, "summary"), /pattern: '\*-archive'/);
  assert.match(job(release, "summary"), /name: release-report/);
  assert.doesNotMatch(job(release, "release"), /name: (ipad-archive|mac-store-archive|release-report)/);
});

test("the test suites run on their own, outside the release workflow", () => {
  assert.match(checks, /^on:\n  workflow_call:/m);
  assert.doesNotMatch(checks, /^  (push|pull_request|schedule):/m);
  assert.doesNotMatch(ci, /^  arch:/m);
  assert.doesNotMatch(ci, /^  windows:/m);
  assert.doesNotMatch(release, /uses: \.\/.github\/workflows\/release-checks.yml/);
  for (const name of platforms) assert.doesNotMatch(job(release, name), /\b(?:lint\w*|assembleDebug\w*|cargo (?:test|nextest|clippy)|xcodebuild test|npm test|node --test)\b/, name);
  assert.doesNotMatch(ci, /uses: \.\/.github\/workflows\/release-checks.yml/);
  assert.match(ci, /group: ci-\$\{\{ github.workflow \}\}-\$\{\{ github.event_name \}\}-/);
});

test("logging cannot hide a failed validation command", () => {
  assert.match(checks, /^defaults:\n  run:\n    shell: bash$/m);
  assert.match(job(checks, "windows"), /    defaults:\n      run:\n        shell: pwsh/);
  const native = job(checks, "windows");
  assert.match(native, /\.\/tools\/windows-vm\/test-native-test-process\.ps1/);
  assert.match(native, /\$exitCode = Invoke-NativeTestProcess \$launch\n +if \(\$exitCode -ne 0\) \{ throw/);
});

test("hosted Windows jobs reserve architecture-specific build time", () => {
  const native = job(checks, "windows");
  assert.match(native, /- architecture: x64\n +target: x86_64-pc-windows-msvc\n +runner: windows-2025\n +timeout_minutes: 120\b/);
  assert.match(native, /- architecture: arm64\n +target: aarch64-pc-windows-msvc\n +runner: windows-11-arm\n +timeout_minutes: 180\b/);
  assert.match(native, /timeout-minutes: \$\{\{ matrix\.timeout_minutes \}\}/);
  assert.match(native, /name: Windows script regressions\n +timeout-minutes: 5\b/);
});

test("hosted CPU checks keep model tests while excluding native GPU cases", () => {
  const renderer = job(checks, "renderer");
  const selected = (crate, name) => {
    const args = renderer.split(`cargo test --locked --release -p ${crate} --lib --`)[1].split("2>&1")[0].match(/[^\s\\]+/g);
    const skips = args.flatMap((arg, i) => arg === "--skip" ? [args[i + 1]] : []);
    const filters = args.filter((arg, i) => !arg.startsWith("--") && args[i - 1] !== "--skip");
    return filters.some(filter => name.includes(filter)) && !skips.some(skip => name.includes(skip));
  };
  const models = "layer-render-wgpu";
  assert.ok(selected(models, "attached::renderer_replacement_keeps_native_stack_usage_bounded"));
  assert.ok(selected(models, "paint_transform::snapshot::tests::transforms_the_shared_page_check_admits_always_plan"));
  assert.ok(!selected(models, "attached::attached_renderer_forwards_fill_preview_and_reveal"));
  assert.ok(!selected(models, "paint_transform::snapshot::tests::captured_mask_aliases_reject_other_storage_and_overwritten_history"));
  assert.match(job(checks, "arch"), /^ +cargo test --locked -p layer-linux-common$/m);
});

test("the summary gate checks only selected packages and never waits on store uploads", () => {
  const gate = job(release, "summary").split("      - name: Require successful packages")[1]
    .match(/python3 - <<'PYCODE'\n([\s\S]*?)\n          PYCODE/)[1].replace(/^          /gm, "");
  const all = ["android", "ipad", "mac", "linux", "windows"];
  const results = Object.fromEntries(["version", ...platforms, "android-publish", "apple-publish", "beta-downloads", "flatpak-beta-publish"].map(name => [name, { result: "success" }]));
  const run = (selected, hasWeb, windowsOnly = false) => spawnSync(process.env.PYTHON ?? "python3", ["-c", gate], {
    env: { ...process.env, PLATFORMS: JSON.stringify(selected), HAS_WEB: String(hasWeb), WINDOWS_PACKAGES_ONLY: String(windowsOnly), RESULTS: JSON.stringify(results) },
    encoding: "utf8",
  });
  assert.equal(run(all, true).status, 0);
  for (const result of ["failure", "cancelled", "skipped"]) {
    results["android-publish"].result = results["apple-publish"].result = results["beta-downloads"].result = results["flatpak-beta-publish"].result = result;
    assert.equal(run(all, true).status, 0, `store uploads ${result}`);
  }
  for (const result of ["failure", "cancelled", "skipped"]) {
    results.android.result = result;
    assert.equal(run(all, true).status, 1, result);
    results.android.result = "success";
  }
  for (const name of platforms.filter(name => name !== "windows")) results[name].result = "skipped";
  assert.equal(run(["windows"], false, true).status, 0);
  assert.equal(run(all, true).status, 1);
  results.android.result = results.apple.result = "success";
  results.windows.result = "skipped";
  assert.equal(run(["android", "ipad", "mac"], false).status, 0);
  results.apple.result = "failure";
  assert.equal(run(["android", "ipad", "mac"], false).status, 1);
});

test("Apple Store jobs reuse retained archives without touching DMG packaging", () => {
  const publish = job(release, "apple-publish");
  assert.match(publish, /platform: \$\{\{ fromJSON\(needs\.version\.outputs\.apple_store_platforms\) \}\}/);
  assert.match(publish, /name: \$\{\{ matrix.platform \}\}-archive/);
  assert.match(publish, /apps\/layer-apple-gpu\/release\.sh \$\{\{ matrix.platform \}\} publish/);
  assert.match(publish, /apps\/layer-apple-gpu\/testflight\.py "\$\{\{ matrix\.platform \}\}" "\$LABEL"/);
  assert.match(job(release, "apple"), /run: apps\/layer-apple-gpu\/release\.sh \$\{\{ matrix.platform \}\}\n/);
  assert.doesNotMatch(publish, /release\.sh.* build|DEVELOPER_ID|notarytool/);
  assert.match(job(release, "apple"), /if: matrix.platform != 'mac'\n        run: ditto/);
  assert.match(job(release, "apple"), /if: matrix.platform == 'mac'\n        uses: actions\/upload-artifact/);
});

test("beta downloads publisher uploads, allows, swaps index, prunes stale keys, and always re-allows", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "capy-beta-dl-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const apk = join(dir, "capycanvas-1.2.0-beta.2-android.apk");
  writeFileSync(apk, "apk-bytes");
  const events = [];
  const putHtml = [];
  const ops = {
    putObject: (key, path, opts) => {
      events.push(["put", key, opts.contentType, opts.cacheControl]);
      if (key.endsWith("index.html")) putHtml.push(readFileSync(path, "utf8"));
    },
    allowDownloads: (web) => events.push(["allow", web]),
    listKeys: async (prefix) => {
      events.push(["list", prefix]);
      return [
        "beta-downloads/android/capycanvas-1.2.0-beta.1-android.apk",
        "beta-downloads/android/capycanvas-1.2.0-beta.2-android.apk",
        "beta-downloads/android/index.html",
      ];
    },
    deleteObject: (key) => events.push(["delete", key]),
  };
  const result = await publishBetaDownloads("android", "1.2.0-beta.2", [apk], "/web", ops);
  assert.deepEqual(events, [
    ["put", "beta-downloads/android/capycanvas-1.2.0-beta.2-android.apk", "application/vnd.android.package-archive", "public, max-age=31536000, immutable"],
    ["allow", "/web"],
    ["put", "beta-downloads/android/index.html", "text/html; charset=utf-8", "public, max-age=300"],
    ["list", "beta-downloads/android/"],
    ["delete", "beta-downloads/android/capycanvas-1.2.0-beta.1-android.apk"],
    ["allow", "/web"],
  ]);
  assert.deepEqual(result.deleted, ["beta-downloads/android/capycanvas-1.2.0-beta.1-android.apk"]);
  assert.match(putHtml[0], /<meta name="robots" content="noindex">/);
  assert.match(putHtml[0], /https:\/\/downloads\.capycanvas\.art\/beta-downloads\/android\/capycanvas-1\.2\.0-beta\.2-android\.apk/);

  const firstEvents = [];
  await publishBetaDownloads("android", "1.2.0-beta.1", [apk], "/web", {
    putObject: (key) => firstEvents.push(["put", key]),
    allowDownloads: () => firstEvents.push(["allow"]),
    listKeys: async () => ["beta-downloads/android/capycanvas-1.2.0-beta.2-android.apk", "beta-downloads/android/index.html"],
    deleteObject: (key) => firstEvents.push(["delete", key]),
  });
  assert.equal(firstEvents.filter(([op]) => op === "allow").length, 2, "first push runs final allowDownloads even with zero stale keys");
  assert.match(renderIndexHtml("windows", "1.2.0-beta.1", ["a.exe"]), /Windows beta/);
});

test("flatpak-beta-publish runs only on signed Linux betas and uses the cloudflare queue", () => {
  const fp = job(release, "flatpak-beta-publish");
  assert.match(fp, /^    needs: \[version, flatpak\]$/m);
  assert.match(fp, /^    environment: cloudflare$/m);
  assert.match(fp, /^    concurrency:\n      group: cloudflare-downloads\n      cancel-in-progress: false$/m);
  assert.match(fp, /bash packaging\/flatpak\/publish\.sh --beta dist\/flatpak/);
  const gate = fp.match(/^    if: (.+)$/m)[1];
  const ctx = (outputs = {}, flatpakResult = "success", cancelled = false) => ({
    needs: {
      version: { outputs: { publish: "true", beta: "true", has_linux: "true", ...outputs } },
      flatpak: { result: flatpakResult },
    },
    cancelled,
  });
  assert.equal(evalExpr(gate, ctx()), true, "signed Linux beta");
  assert.equal(evalExpr(gate, ctx({ beta: "false" })), false, "release skips flatpak-beta-publish");
  assert.equal(evalExpr(gate, ctx({ publish: "false" })), false, "dry run skips flatpak-beta-publish");
  assert.equal(evalExpr(gate, ctx({ has_linux: "false" })), false, "non-Linux beta skips flatpak-beta-publish");
  assert.equal(evalExpr(gate, ctx({}, "failure")), false, "failed flatpak build skips publish");
  assert.equal(evalExpr(gate, ctx({}, "success", true)), false, "cancelled run skips publish");

  const wranglerBeta = JSON.parse(readFileSync(join(root, "packaging/flatpak/cloudflare/wrangler-beta.jsonc"), "utf8"));
  assert.equal(wranglerBeta.name, "capycanvas-flatpak-beta");
  assert.equal(wranglerBeta.routes[0].pattern, "flatpak-beta.capycanvas.art");
  assert.equal(wranglerBeta.routes[0].custom_domain, true);
});

test("Windows beta installer separates numeric VIProductVersion from DisplayVersion", () => {
  const pkg = readFileSync(join(root, "apps/layer-windows-gpu/packaging/package-installer.ps1"), "utf8");
  const nsi = readFileSync(join(root, "apps/layer-windows-gpu/packaging/installer.nsi"), "utf8");
  const verify = readFileSync(join(root, "apps/layer-windows-gpu/packaging/test-installer.ps1"), "utf8");
  assert.match(pkg, /\$BetaVersion=\$env:CAPY_BETA_VERSION/);
  assert.match(pkg, /"-DDISPLAY_VERSION=\$DisplayVersion"/);
  assert.match(pkg, /display_version=\$DisplayVersion/);
  assert.match(nsi, /VIProductVersion "\$\{VERSION\}"/);
  assert.match(nsi, /WriteRegStr HKCU "\$\{UNINSTALL\}" "DisplayVersion" "\$\{DISPLAY_VERSION\}"/);
  assert.match(verify, /\$result\.display_version/);
});
