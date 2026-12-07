import assert from "node:assert/strict";
import test from "node:test";
import { gpuEnvironment } from "./gpu.js";

test("platform hints identify the system and browser without deciding support", () => {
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
