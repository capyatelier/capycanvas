import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync, rmSync, readFileSync, readdirSync, symlinkSync } from "node:fs";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, extname, join, posix } from "node:path";
import { runInNewContext } from "node:vm";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { gpuEnvironment, gpuProblem, showGpuNotice } from "../layer-web-gpu/gpu.js";
import { FakeElement } from "./fake-dom.mjs";

test("filter icons declare theme paint without GTK's symbolic CSS", () => {
  for (const name of ["exposure", "vibrance", "black_white", "gradient_map", "posterize"]) {
    const svg = readFileSync(new URL(`../../assets/icons/layer-${name}-symbolic.svg`, import.meta.url), "utf8");
    // The shared icon audit replaced several outlines with filled silhouettes.
    // Either geometry is valid; browsers must not depend on GTK's CSS to paint it.
    assert.match(svg, /<svg\b[^>]*fill="(?:none|currentColor)"/);
    assert.match(svg, /(?:fill|stroke)="currentColor"/);
  }
});

test("GPU help distinguishes missing support, insecure access and no adapter", () => {
  assert.match(gpuProblem({ secure: false, api: false })[1], /secure connection/);
  assert.match(gpuProblem({ secure: true, api: false })[1], /WebGPU is not available/);
  assert.match(gpuProblem({ secure: true, api: false, ui: false })[1], /out of date/);
  assert.match(gpuProblem({ secure: false, api: false, ui: false })[1], /secure connection/);
  assert.deepEqual(gpuProblem({ secure: true, api: true, stage: "adapter" }), [
    "Could not initialize canvas", "Your browser could not find a GPU adapter.",
  ]);
  assert.match(gpuProblem({ secure: true, api: true, stage: "device" })[1], /found a GPU but could not start/);
  for (const stage of ["renderer", undefined])
    assert.match(gpuProblem({ secure: true, api: true, stage })[1], /canvas renderer/);
});

function fakeBrowser(t, { userAgent, platform, popover = true, clipboard }) {
  for (const name of ["navigator", "isSecureContext", "document", "HTMLElement"]) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    t.after(() => original ? Object.defineProperty(globalThis, name, original) : delete globalThis[name]);
  }
  Object.defineProperty(globalThis, "isSecureContext", { configurable: true, value: true });
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: {
    gpu: popover ? {} : undefined, userAgent, platform, maxTouchPoints: 0, clipboard,
  }});
  const element = (tagName, className = "", textContent = "") => Object.assign(new FakeElement(), {
    tagName, className, textContent, children: [], attributes: new Map(), listeners: {}, hidden: false,
    removeAttribute(name) { this.attributes.delete(name); },
    append(...nodes) { FakeElement.prototype.append.call(this, ...nodes.map(node => typeof node === "string" ? element("#text", "", node) : node)); },
  });
  Object.defineProperty(globalThis, "document", { configurable: true, value: { createElement: tag => element(tag) } });
  Object.defineProperty(globalThis, "HTMLElement", { configurable: true, value: popover ? class { showPopover() {} } : class {} });
  const nodes = node => [node, ...node.children.filter(child => typeof child === "object").flatMap(nodes)];
  const text = node => [node.textContent, ...node.children.map(child => typeof child === "string" ? child : text(child))].join(" ");
  return { container: element("section"), nodes, text };
}

test("GPU failure notice retains the cause, unhides itself and offers restart", async t => {
  const copied = [];
  const { container, nodes, text } = fakeBrowser(t, { userAgent: "X11; Linux x86_64 Chrome/150", platform: "Linux",
    clipboard: { writeText: async value => copied.push(value) } });
  let retries = 0;
  for (const error of [{ stage: "device", message: "capy-test: device refused" },
    new Error("capy-test: native compiler failure"), "capy-test: escaped rejection"]) {
    container.hidden = true;
    container.setAttribute('data-launch', 'loading');
    showGpuNotice({ container, error, restart: () => retries++, restartLabel: "Restart canvas" });
    assert.equal(container.hidden, false);
    assert.equal(container.attributes.has('data-launch'), false, 'The diagnostic replaces the full launch cover');
    assert.ok(text(container).includes(error.message ?? String(error)));
    const retry = nodes(container).filter(node => node.tagName === "button" && node.textContent === "Restart canvas");
    assert.equal(retry.length, 1);
    retry[0].dispatchEvent({ type: "click" });
    const copies = nodes(container).filter(node => node.tagName === "button" && node.getAttribute("aria-label")?.startsWith("Copy "));
    assert.equal(copies.length, 4);
    for (const copy of copies) {
      copy.dispatchEvent({ type: "click" });
      await Promise.resolve();
      assert.equal(copy.textContent, "Copied");
    }
  }
  assert.equal(retries, 3);
  assert.equal(copied.length, 12);
});

test("An outdated browser gets update help without a restart or diagnostic", t => {
  for (const [userAgent, platform, help, list] of [
    ["Linux; Android 10; K Chrome/111.0.0.0 Mobile Safari/537.36", "Linux armv8l", /Try the latest Chrome.*Update Chrome and Android/, false],
    ["Windows NT 10.0 Chrome/111 Safari/537.36", "Win32", /Update your browser.*Install the latest version/, true],
  ]) {
    const { container, nodes, text } = fakeBrowser(t, { userAgent, platform, popover: false });
    container.hidden = true;
    showGpuNotice({ container });
    assert.equal(container.hidden, false);
    const all = nodes(container);
    assert.equal(all.find(node => node.className === "gpu-cause").textContent, "Your browser is out of date.");
    assert.equal(all.filter(node => node.tagName === "button").length, 0);
    assert.equal(all.filter(node => node.className === "diagnostic-detail").length, 0);
    assert.match(text(container).replace(/\s+/g, " "), help);
    assert.doesNotMatch(text(container), /chrome:\/\/|graphics acceleration/);
    assert.equal(all.some(node => node.className === "gpu-browsers"), list);
  }
});

test("GPU help identifies platforms without using browser identity to decide support", () => {
  for (const [userAgent, system, browser] of [
    ["Windows NT 10.0 Chrome/150 Safari/537.36", "windows", "chromium"],
    ["Windows NT 10.0 Chrome/150 Safari/537.36 Edg/150", "windows", "edge"],
    ["Windows NT 10.0 Firefox/150", "windows", "firefox"],
    ["Macintosh Chrome/150 Safari/537.36", "mac", "chromium"],
    ["Macintosh Version/26.0 Safari/605.1.15", "mac", "safari"],
    ["Macintosh Firefox/150", "mac", "firefox"],
    ["X11; Linux x86_64 Chrome/150", "linux", "chromium"],
    ["X11; Linux x86_64 Firefox/150", "linux", "firefox"],
    ["X11; CrOS x86_64 Chrome/150", "chromeos", "chromium"],
    ["Linux; Android 12 Chrome/150 Mobile Safari/537.36", "android", "chromium"],
    ["Android 14 Firefox/150", "android", "firefox"],
    ["iPhone; CPU iPhone OS 26_0 Version/26 Mobile Safari/605.1", "ios", "webkit"],
    ["iPad; CPU OS 26_0 Version/26 Mobile Safari/605.1", "ios", "webkit"],
    ["Macintosh CriOS/150 Version/26 Safari/605.1", "ios", "webkit"],
    ["iPhone FxiOS/150 Mobile Safari/605.1", "ios", "webkit"],
    ["iPhone EdgiOS/150 Mobile Safari/605.1", "ios", "webkit"],
    ["Unknown browser", "other", "other"],
  ]) assert.deepEqual(gpuEnvironment({ userAgent }), { system, browser }, userAgent);
  assert.deepEqual(gpuEnvironment({ userAgent: "Macintosh Version/26 Safari/605.1", platform: "MacIntel", maxTouchPoints: 5 }),
    { system: "ios", browser: "webkit" }, "Desktop-mode iPad is not a Mac");
  assert.deepEqual(gpuEnvironment({ userAgent: "X11; Linux x86_64 Chrome/150", userAgentData: { platform: "Android" } }),
    { system: "android", browser: "chromium" }, "Android desktop mode respects client hints");
});

test("the source page opts out of Dark Reader before loading app styles", () => {
  const html = readFileSync(new URL("index.html", import.meta.url), "utf8");
  assert.match(html, /<meta name="darkreader-lock"/);
  assert.ok(html.indexOf('name="darkreader-lock"') < html.indexOf('rel="stylesheet"'));
  assert.match(html, /name="color-scheme" content="dark light"/);
  assert.match(html, /name="theme-color" content="#333333"/);
});
