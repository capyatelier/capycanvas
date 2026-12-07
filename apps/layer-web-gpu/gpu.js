// Platform/browser hints select help only. Never use them to gate GPU startup.
export function gpuEnvironment({ userAgent = "", platform = "", maxTouchPoints = 0, userAgentData } = {}) {
  const os = userAgentData?.platform || platform;
  const ios = /iPhone|iPad|iPod|CriOS|FxiOS|EdgiOS/.test(userAgent)
    || (/Mac/.test(os + userAgent) && maxTouchPoints > 1);
  const system = ios ? "ios"
    : /Android/.test(os + userAgent) ? "android"
    : /CrOS|Chrome OS/.test(os + userAgent) ? "chromeos"
    : /Win/.test(os + userAgent) ? "windows"
    : /Mac/.test(os + userAgent) ? "mac"
    : /Linux/.test(os + userAgent) ? "linux" : "other";
  const browser = ios ? "webkit"
    : /Edg\//.test(userAgent) ? "edge"
    : /Firefox\//.test(userAgent) ? "firefox"
    : /Chrome\/|Chromium\//.test(userAgent) ? "chromium"
    : /Version\/.*Safari\//.test(userAgent) ? "safari" : "other";
  return { system, browser };
}
