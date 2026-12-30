import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { putObject } from "./cloudflare_r2.mjs";
import { publishBetaDownloads, renderIndexHtml } from "./publish_beta_downloads.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const workflow = name => readFileSync(root + `.github/workflows/${name}.yml`, "utf8").replace(/\r\n/g, "\n");
const action = name => readFileSync(root + `.github/actions/${name}/action.yml`, "utf8").replace(/\r\n/g, "\n");
const release = workflow("release");
const beta = workflow("beta");
const checks = workflow("release-checks");
const ci = workflow("ci");
const androidPublishAction = action("android-publish");
const applePublishAction = action("apple-publish");
const job = (source, name) => source.match(new RegExp(`^  ${name}:\\n([\\s\\S]*?)(?=^  [\\w-]+:|$(?![\\s\\S]))`, "m"))?.[1];
const jobNames = source => [...source.split(/^jobs:\n/m)[1].matchAll(/^  ([a-z0-9-]+):\n/gm)].map(match => match[1]);
const jobNeeds = body => {
  const list = body.match(/^    needs: \[(.+)\]$/m)?.[1];
  if (list) return list.split(/,\s*/);
  const single = body.match(/^    needs: ([a-z0-9-]+)$/m)?.[1];
  return single ? [single] : [];
};
const evalExpr = (expression, ctx) => Function(
  "github", "inputs", "needs", "matrix", "always", "cancelled", "contains",
  `return (${expression.replace(/^\$\{\{\s*|\s*\}\}$/g, "").replace(/\bneeds\.([a-z0-9-]+)\./g, 'needs["$1"].')});`,
)(
  ctx.github ?? {},
  ctx.inputs ?? {},
  ctx.needs ?? {},
  ctx.matrix ?? {},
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

test("releases gate stores on every selected build while betas approve release once in one wave", () => {
  for (const name of platforms) assert.match(job(release, name), /^    needs: version$/m);
  for (const name of ["android-publish", "apple-publish"]) {
    const needs = jobNeeds(job(release, name));
    for (const prerequisite of platforms) assert.ok(needs.includes(prerequisite), `${name}: ${prerequisite}`);
    assert.ok(!needs.includes("checks"), `${name}: checks`);
  }
  const androidGate = job(release, "android-publish").match(/^    if: (.+)$/m)[1];
  const appleGate = job(release, "apple-publish").match(/^    if: (.+)$/m)[1];
  const downloads = job(release, "beta-downloads");
  const downloadsGate = downloads.match(/^    if: (.+)$/m)[1];
  assert.deepEqual(jobNeeds(downloads), ["version", "android", "windows", "apple"]);
  assert.doesNotMatch(downloads, /needs\.android-publish\b/);
  const baseNeeds = (overrides = {}) => ({
    version: {
      outputs: {
        publish: "true",
        beta: "false",
        has_web: "true",
        has_linux: "true",
        has_android: "true",
        has_windows: "true",
        has_mac: "true",
        has_apple: "true",
        has_apple_store: "true",
        ...overrides.outputs,
      },
    },
    web: { result: "success" },
    flatpak: { result: "success" },
    android: { result: "success" },
    windows: { result: "success" },
    apple: { result: "success" },
    "android-publish": { result: "skipped" },
    "apple-publish": { result: "skipped" },
    summary: { result: "success" },
    ...overrides.jobs,
  });

  assert.equal(evalExpr(androidGate, { needs: baseNeeds() }), true, "full release");
  assert.equal(evalExpr(appleGate, { needs: baseNeeds() }), true, "full release apple");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ jobs: { windows: { result: "failure" } } }) }), false, "release blocked by failed sibling");
  assert.equal(evalExpr(appleGate, { needs: baseNeeds({ jobs: { android: { result: "failure" } } }) }), false, "apple release blocked by failed sibling");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ jobs: { web: { result: "skipped" }, flatpak: { result: "skipped" }, windows: { result: "skipped" }, apple: { result: "skipped" } } }) }), true, "partial release");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ outputs: { beta: "true" } }) }), false, "beta never runs android-publish job");
  assert.equal(evalExpr(appleGate, { needs: baseNeeds({ outputs: { beta: "true" } }) }), false, "beta never runs apple-publish job");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds({ outputs: { publish: "false" } }) }), false, "dry run never publishes");
  assert.equal(evalExpr(androidGate, { needs: baseNeeds(), cancelled: true }), false, "cancelled never publishes");

  const betaCtx = {
    github: { event_name: "workflow_dispatch", ref_type: "tag" },
    needs: baseNeeds({ outputs: { beta: "true", has_web: "false" } }),
  };
  const releaseEnvForBeta = new Set();
  const needsGraph = new Map();
  for (const name of jobNames(release)) {
    const body = job(release, name);
    needsGraph.set(name, jobNeeds(body));
    const gate = body.match(/^    if: (.+)$/m)?.[1];
    if (gate && !evalExpr(gate, betaCtx)) continue;
    const envRaw = body.match(/^    environment: (.+)$/m)?.[1]?.trim();
    if (!envRaw) continue;
    const envName = envRaw.startsWith("${{") ? evalExpr(envRaw, betaCtx) : envRaw;
    if (envName === "release") releaseEnvForBeta.add(name);
  }
  assert.deepEqual([...releaseEnvForBeta].sort(), ["android", "apple", "flatpak", "windows"]);
  const ancestors = name => {
    const seen = new Set();
    const stack = [...(needsGraph.get(name) ?? [])];
    while (stack.length) {
      const parent = stack.pop();
      if (seen.has(parent)) continue;
      seen.add(parent);
      stack.push(...(needsGraph.get(parent) ?? []));
    }
    return seen;
  };
  for (const name of releaseEnvForBeta) {
    for (const parent of ancestors(name)) {
      assert.ok(!releaseEnvForBeta.has(parent), `${name} must not depend on release-env job ${parent}`);
    }
  }

  const androidBetaStep = job(release, "android").match(/- if: (.+)\n        uses: \.\/\.github\/actions\/android-publish/)?.[1];
  assert.ok(androidBetaStep, "android job calls android-publish action on betas");
  assert.equal(evalExpr(androidBetaStep, { needs: baseNeeds({ outputs: { publish: "true", beta: "true" } }) }), true);
  assert.equal(evalExpr(androidBetaStep, { needs: baseNeeds({ outputs: { publish: "true", beta: "false" } }) }), false);
  assert.equal(evalExpr(androidBetaStep, { needs: baseNeeds({ outputs: { publish: "false", beta: "true" } }) }), false);

  const appleBetaStep = job(release, "apple").match(/- if: (.+)\n        uses: \.\/\.github\/actions\/apple-publish/)?.[1];
  assert.ok(appleBetaStep, "apple job calls apple-publish action on betas");
  assert.equal(evalExpr(appleBetaStep, { needs: baseNeeds({ outputs: { publish: "true", beta: "true" } }), matrix: { platform: "ipad" } }), true, "ipad");
  assert.equal(evalExpr(appleBetaStep, { needs: baseNeeds({ outputs: { publish: "true", beta: "false" } }), matrix: { platform: "ipad" } }), false, "ipad release");
  assert.equal(evalExpr(appleBetaStep, { needs: baseNeeds({ outputs: { publish: "false", beta: "true" } }), matrix: { platform: "ipad" } }), false, "ipad dry run");
  assert.equal(evalExpr(appleBetaStep, { needs: baseNeeds({ outputs: { publish: "true", beta: "true" } }), matrix: { platform: "mac" } }), false, "the Mac beta is a download, not TestFlight");

  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_windows: "false", has_mac: "false" }, jobs: { windows: { result: "skipped" } } }) }), true, "android beta publishes downloads page");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_android: "false", has_windows: "false" }, jobs: { android: { result: "skipped" }, windows: { result: "skipped" }, apple: { result: "success" } } }) }), true, "mac beta publishes downloads page");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_android: "false", has_windows: "false" }, jobs: { android: { result: "skipped" }, windows: { result: "skipped" }, apple: { result: "failure" } } }) }), false, "failed mac beta skips downloads page");
  const macDownloadStep = downloads.match(/- name: Publish the Mac beta download page\n        if: (.+)\n[\s\S]*?run: (.+)/);
  assert.ok(macDownloadStep, "beta-downloads publishes the Mac DMG");
  assert.equal(macDownloadStep[2], 'node tools/build/publish_beta_downloads.mjs mac "$LABEL" dist/mac/*.dmg');
  assert.equal(evalExpr(macDownloadStep[1], { needs: baseNeeds({ outputs: { beta: "true" } }) }), true);
  assert.equal(evalExpr(macDownloadStep[1], { needs: baseNeeds({ outputs: { beta: "true", has_mac: "false" } }) }), false);
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "false" } }) }), false, "release skips beta-downloads");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_android: "false", has_windows: "true" }, jobs: { android: { result: "skipped" }, windows: { result: "success" } } }) }), true, "windows beta publishes downloads page");
  assert.equal(evalExpr(downloadsGate, { needs: baseNeeds({ outputs: { beta: "true", has_android: "true", has_windows: "false", has_mac: "false" }, jobs: { android: { result: "failure" }, windows: { result: "skipped" } } }) }), false, "failed android beta skips downloads page");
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

test("Push beta validates before tagging, serializes tag creation, and dispatches with publish=true", (t) => {
  assert.match(beta, /^concurrency:\n  group: push-beta\n  cancel-in-progress: false$/m);
  assert.match(beta, /^permissions:\n  contents: write\n  actions: write$/m);
  const openTestingInput = beta.match(/^      play_open_testing:\n((?:        .*\n)+)/m)?.[1];
  assert.ok(openTestingInput, "play_open_testing input exists");
  const openTestingDefault = openTestingInput.match(/^        default: (\S+)$/m)?.[1];
  assert.equal(openTestingDefault, "true");
  assert.match(openTestingInput, /internal testing/i);
  const push = job(beta, "push");
  const prepareIndex = push.indexOf("- id: prepare");
  const tagIndex = push.indexOf("- name: Create and push annotated beta tag");
  const dispatchIndex = push.indexOf("- name: Dispatch release workflow");
  assert.ok(prepareIndex >= 0 && prepareIndex < tagIndex && tagIndex < dispatchIndex);
  assert.doesNotMatch(push, /Play open testing requires Android/);
  assert.match(push, /git ls-remote --tags origin "refs\/tags\/v\$version-beta\.\*" \| python3 tools\/build\/build_number\.py next-beta "\$version"/);
  assert.doesNotMatch(push, /git ls-remote.*<<['"]?PY/);
  assert.match(push, /gh workflow run release\.yml --ref "\$TAG" -f publish=true -f platforms="\$PLATFORMS"/);
  assert.equal((push.match(/PLAY_OPEN_TESTING: \$\{\{ steps\.prepare\.outputs\.play_open_testing \}\}/g) ?? []).length, 2);

  const stepScript = (step) => step.split("        run: |\n")[1]
    .split("\n")
    .filter(line => line.startsWith("          ") || !line.trim())
    .map(line => line.slice(10))
    .join("\n");
  const prepareScript = stepScript(push.slice(prepareIndex, tagIndex));
  const tagScript = stepScript(push.slice(tagIndex, dispatchIndex));

  const dir = mkdtempSync(join(tmpdir(), "capy-push-beta-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const origin = join(dir, "origin.git");
  const work = join(dir, "work");
  const bin = join(dir, "bin");
  mkdirSync(origin, { recursive: true });
  mkdirSync(work, { recursive: true });
  mkdirSync(bin, { recursive: true });
  const git = (cwd, ...args) => {
    const res = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd, encoding: "utf8" });
    assert.equal(res.status, 0, `${args.join(" ")}: ${res.stderr}`);
    return res.stdout.trim();
  };
  git(origin, "init", "--bare", "-q");
  git(origin, "config", "uploadpack.allowReachableSHA1InWant", "true");
  git(work, "init", "-q", "-b", "main");
  writeFileSync(join(work, "Cargo.toml"), '[workspace.package]\nversion = "1.2.0"\n');
  git(work, "add", "Cargo.toml");
  git(work, "commit", "-qm", "init");
  const sha = git(work, "rev-parse", "HEAD");
  git(work, "remote", "add", "origin", `file://${origin}`);
  git(work, "push", "-q", "origin", "main");
  symlinkSync(join(root, "tools"), join(work, "tools"));

  const cargoB64 = Buffer.from('[workspace.package]\nversion = "1.2.0"\n').toString("base64");
  const ghPath = join(bin, "gh");
  writeFileSync(ghPath, [
    "#!/bin/bash",
    'case "$2" in',
    `  */commits/*) echo "${sha}" ;;`,
    `  */contents/Cargo.toml*) echo "${cargoB64}" ;;`,
    '  */compare/*) echo "identical" ;;',
    '  *) exit 1 ;;',
    "esac",
  ].join("\n") + "\n");
  chmodSync(ghPath, 0o755);

  let runIndex = 0;
  const runPush = (inputs) => {
    const outFile = join(dir, `out-${++runIndex}`);
    writeFileSync(outFile, "");
    const baseEnv = {
      ...process.env,
      PATH: `${bin}:${process.env.PATH}`,
      GITHUB_REPOSITORY: "capyatelier/capycanvas",
      GITHUB_OUTPUT: outFile,
      TARGET_REF: "main",
      ANDROID: "false",
      IPAD: "false",
      MAC: "false",
      LINUX: "false",
      WINDOWS: "false",
      PLAY_OPEN_TESTING: openTestingDefault,
      NOTES: "",
      ...inputs,
    };
    const prep = spawnSync("bash", ["-e", "-c", prepareScript], { cwd: work, env: baseEnv, encoding: "utf8" });
    assert.equal(prep.status, 0, prep.stdout + prep.stderr);
    const outputs = Object.fromEntries(readFileSync(outFile, "utf8").trim().split("\n").map(line => line.split("=")));
    const tagRes = spawnSync("bash", ["-e", "-c", tagScript], {
      cwd: work,
      env: {
        ...baseEnv,
        SHA: outputs.sha,
        TAG: outputs.tag,
        LABEL: outputs.label,
        PLATFORMS: outputs.platforms,
        PLAY_OPEN_TESTING: outputs.play_open_testing,
      },
      encoding: "utf8",
    });
    assert.equal(tagRes.status, 0, tagRes.stdout + tagRes.stderr);
    return { outputs, message: git(origin, "tag", "-l", "--format=%(contents)", outputs.tag) };
  };

  const linuxOnly = runPush({ LINUX: "true" });
  assert.equal(linuxOnly.outputs.play_open_testing, "false");
  assert.match(linuxOnly.message, /^Platforms: linux$/m);
  assert.match(linuxOnly.message, /^Play-Open-Testing: false$/m);

  const androidDefault = runPush({ ANDROID: "true" });
  assert.equal(androidDefault.outputs.play_open_testing, "true");
  assert.match(androidDefault.message, /^Platforms: android$/m);
  assert.match(androidDefault.message, /^Play-Open-Testing: true$/m);

  const androidInternal = runPush({ ANDROID: "true", PLAY_OPEN_TESTING: "false" });
  assert.equal(androidInternal.outputs.play_open_testing, "false");
  assert.match(androidInternal.message, /^Platforms: android$/m);
  assert.match(androidInternal.message, /^Play-Open-Testing: false$/m);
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
  assert.match(publish, /uses: \.\/\.github\/actions\/apple-publish\n/);
  assert.match(applePublishAction, /bash apps\/layer-apple-gpu\/release\.sh "\$PLATFORM" publish/);
  assert.match(applePublishAction, /python3 apps\/layer-apple-gpu\/testflight\.py "\$PLATFORM" "\$LABEL"/);
  assert.match(job(release, "apple"), /run: apps\/layer-apple-gpu\/release\.sh \$\{\{ matrix.platform \}\}\n/);
  assert.doesNotMatch(publish, /release\.sh.* build|DEVELOPER_ID|notarytool/);
  assert.match(job(release, "apple"), /if: matrix.platform != 'mac'\n        run: ditto/);
  assert.match(job(release, "apple"), /if: matrix.platform == 'mac'\n        uses: actions\/upload-artifact/);
});

test("store publish steps live once in composite actions reused by build and publish jobs", () => {
  const count = (text, pattern) => (text.match(pattern) ?? []).length;
  for (const [name, source] of [["android-publish", androidPublishAction], ["apple-publish", applePublishAction]]) {
    assert.match(source, /^  using: composite$/m, name);
    assert.doesNotMatch(source, /\b(?:secrets|vars)\./, `${name} takes secrets and vars as inputs`);
    const runSteps = source.split(/^    - /m).slice(1).filter(step => /\brun:/.test(step));
    assert.ok(runSteps.length > 0, `${name} has run steps`);
    for (const step of runSteps) assert.match(step, /^ *shell: bash$/m, `${name} run step sets shell: bash`);
  }
  assert.equal(count(release, /uses: \.\/\.github\/actions\/android-publish\b/g), 2);
  assert.equal(count(release, /uses: \.\/\.github\/actions\/apple-publish\b/g), 2);
  assert.match(job(release, "android"), /uses: \.\/\.github\/actions\/android-publish\b/);
  assert.match(job(release, "android-publish"), /uses: \.\/\.github\/actions\/android-publish\b/);
  assert.match(job(release, "apple"), /uses: \.\/\.github\/actions\/apple-publish\b/);
  assert.match(job(release, "apple-publish"), /uses: \.\/\.github\/actions\/apple-publish\b/);

  for (const pattern of [
    /google-github-actions\/auth@/g,
    /tools\/build\/android_publish\.py upload\b/g,
    /tools\/build\/android_apk\.py download\b/g,
    /name: android-apk-package\b/g,
    /tools\/build\/android_publish\.py promote "\$VERSION" internal\b/g,
    /tools\/build\/android_publish\.py promote "\$VERSION" beta\b/g,
  ]) {
    assert.equal(count(androidPublishAction, pattern), 1, `android-publish action: ${pattern}`);
    assert.equal(count(job(release, "android") + job(release, "android-publish"), pattern), 0, `release.yml android jobs: ${pattern}`);
  }
  for (const pattern of [
    /apps\/layer-apple-gpu\/release\.sh [^\n]* publish\b/g,
    /apps\/layer-apple-gpu\/testflight\.py\b/g,
  ]) {
    assert.equal(count(applePublishAction, pattern), 1, `apple-publish action: ${pattern}`);
    assert.equal(count(release, pattern), 0, `release.yml: ${pattern}`);
  }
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

test("Mac and Windows beta packages, including the Windows ZIPs, also go up under names that always mean the newest beta", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "capy-beta-win-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const installers = ["x64", "arm64"].map(architecture => join(dir, `capycanvas-1.2.0-beta.8-windows-${architecture}-setup.exe`));
  const archives = ["x64", "arm64"].map(architecture => join(dir, `capycanvas-1.2.0-beta.8-windows-${architecture}.zip`));
  for (const path of [...installers, ...archives]) writeFileSync(path, "package-bytes");
  const windowsJob = job(release, "windows");
  assert.match(windowsJob, /^          Copy-Item \(Get-Content \$portable -Raw \| ConvertFrom-Json\)\.archive dist$/m, "betas keep the portable ZIP");
  assert.match(windowsJob, /^          if \(-not \$beta\) \{ Copy-Item \(Get-Content \$msix -Raw \| ConvertFrom-Json\)\.archive dist \}$/m, "only releases keep the MSIX");
  assert.match(job(release, "beta-downloads"), /publish_beta_downloads\.mjs windows "\$LABEL" dist\/windows\/\*\.exe dist\/windows\/\*\.zip/);
  const puts = [];
  const result = await publishBetaDownloads("windows", "1.2.0-beta.8", [...installers, ...archives], "/web", {
    putObject: (key, path, opts) => puts.push([key, opts.cacheControl, opts.contentType]),
    allowDownloads: () => {},
    listKeys: async () => [
      "beta-downloads/windows/capycanvas-1.2.0-beta.7-windows-x64-setup.exe",
      "beta-downloads/windows/capycanvas-beta-windows-x64-setup.exe",
      "beta-downloads/windows/capycanvas-beta-windows-arm64-setup.exe",
      "beta-downloads/windows/index.html",
    ],
    deleteObject: () => {},
  });
  assert.deepEqual(puts.slice(0, 8), [
    ["beta-downloads/windows/capycanvas-1.2.0-beta.8-windows-x64-setup.exe", "public, max-age=31536000, immutable", "application/octet-stream"],
    ["beta-downloads/windows/capycanvas-beta-windows-x64-setup.exe", "no-cache", "application/octet-stream"],
    ["beta-downloads/windows/capycanvas-1.2.0-beta.8-windows-arm64-setup.exe", "public, max-age=31536000, immutable", "application/octet-stream"],
    ["beta-downloads/windows/capycanvas-beta-windows-arm64-setup.exe", "no-cache", "application/octet-stream"],
    ["beta-downloads/windows/capycanvas-1.2.0-beta.8-windows-x64.zip", "public, max-age=31536000, immutable", "application/zip"],
    ["beta-downloads/windows/capycanvas-beta-windows-x64.zip", "no-cache", "application/zip"],
    ["beta-downloads/windows/capycanvas-1.2.0-beta.8-windows-arm64.zip", "public, max-age=31536000, immutable", "application/zip"],
    ["beta-downloads/windows/capycanvas-beta-windows-arm64.zip", "no-cache", "application/zip"],
  ]);
  assert.deepEqual(result.deleted, ["beta-downloads/windows/capycanvas-1.2.0-beta.7-windows-x64-setup.exe"]);
  await assert.rejects(publishBetaDownloads("windows", "1.2.0-beta.9", installers, "/web", { putObject: () => {}, allowDownloads: () => {} }), /does not start with capycanvas-1\.2\.0-beta\.9-/);
  const dmg = join(dir, "capycanvas-1.2.0-beta.8-macos-arm64.dmg");
  writeFileSync(dmg, "dmg-bytes");
  const macPuts = [];
  await publishBetaDownloads("mac", "1.2.0-beta.8", [dmg], "/web", {
    putObject: (key, path, opts) => macPuts.push([key, opts.contentType, opts.cacheControl]),
    allowDownloads: () => {},
    listKeys: async () => [],
    deleteObject: () => {},
  });
  assert.deepEqual(macPuts.slice(0, 2), [
    ["beta-downloads/mac/capycanvas-1.2.0-beta.8-macos-arm64.dmg", "application/x-apple-diskimage", "public, max-age=31536000, immutable"],
    ["beta-downloads/mac/capycanvas-beta-macos-arm64.dmg", "application/x-apple-diskimage", "no-cache"],
  ]);
});

test("beta downloads of any size upload through R2's S3 interface with the Cloudflare token's own key", async (t) => {
  const names = ["CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID"];
  const saved = names.map(name => process.env[name]);
  t.after(() => names.forEach((name, i) => saved[i] === undefined ? delete process.env[name] : process.env[name] = saved[i]));
  [process.env.CLOUDFLARE_API_TOKEN, process.env.CLOUDFLARE_ACCOUNT_ID] = ["token-value", "account"];
  const runs = [];
  const run = (...args) => runs.push(args);
  const opts = { contentType: "application/vnd.android.package-archive", cacheControl: "no-cache" };
  const verify = body => async (url, { headers }) => {
    assert.equal(url, "https://api.cloudflare.com/client/v4/accounts/account/tokens/verify");
    assert.equal(headers.authorization, "Bearer token-value");
    return { status: body.success ? 200 : 401, json: async () => body };
  };
  await putObject("beta-downloads/android/a.apk", "dist/a.apk", opts, { fetchImpl: verify({ success: true, result: { id: "token-id" } }), run });
  const [[command, args, { env }]] = runs;
  assert.equal(command, "aws");
  assert.deepEqual(args, ["s3", "cp", "dist/a.apk", "s3://capycanvas-downloads/beta-downloads/android/a.apk", "--only-show-errors", "--content-type", opts.contentType, "--cache-control", opts.cacheControl]);
  assert.equal(env.AWS_ACCESS_KEY_ID, "token-id");
  assert.equal(env.AWS_SECRET_ACCESS_KEY, "e6c02a5742ea9d4de588eb9b9de7bed43dc17011552186bed3e98b2c5958ff4a");
  assert.equal(env.AWS_ENDPOINT_URL, "https://account.r2.cloudflarestorage.com");
  await assert.rejects(putObject("k", "f", opts, { fetchImpl: verify({ success: false, errors: ["denied"] }), run }), /failed with 401: \["denied"\]/);
  assert.equal(runs.length, 1);
});

test("one platform's failed beta download never skips another platform's", () => {
  const steps = job(release, "beta-downloads").split(/^      - /m).slice(1);
  const publishing = ["windows", "mac"].flatMap(platform => steps.filter(step => step.includes(`has_${platform} == 'true'`)));
  assert.equal(publishing.length, 4);
  for (const step of publishing) assert.match(step, /if: \$\{\{ !cancelled\(\) && /);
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

test("Windows beta ZIP carries the beta label and names the beta's own settings folder", () => {
  const pkg = readFileSync(join(root, "apps/layer-windows-gpu/packaging/package.ps1"), "utf8");
  assert.match(pkg, /^    \$beta=\$env:CAPY_BETA_VERSION$/m);
  assert.match(pkg, /\$label='capycanvas-'\+\$\(if\(\$beta\)\{\$beta\}else\{\$version\}\)\+'-windows-'\+\$Architecture/);
  assert.match(pkg, /\.Replace\('NAME',\$\(if\(\$beta\)\{'Capy Canvas Beta'\}else\{'Capy Canvas'\}\)\)\.Replace\('FOLDER',\$\(if\(\$beta\)\{'CapyCanvas-Beta'\}else\{'CapyCanvas'\}\)\)/);
  assert.match(pkg, /AppData\\Roaming\\CapyAtelier\\FOLDER\nand AppData\\Local\\CapyAtelier\\FOLDER;/);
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
