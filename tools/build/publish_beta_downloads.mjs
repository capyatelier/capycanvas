import { mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, extname, join } from "node:path";
import { allowDownloads, deleteObject, listKeys, prunePrefix, putObject } from "./cloudflare_r2.mjs";

export const DOWNLOADS_ORIGIN = "https://downloads.capycanvas.art";
const PLATFORMS = { android: { name: "Android", latest: false }, windows: { name: "Windows", latest: true }, mac: { name: "Mac", latest: true } };
const CONTENT_TYPES = {
  ".apk": "application/vnd.android.package-archive",
  ".exe": "application/octet-stream",
  ".dmg": "application/x-apple-diskimage",
  ".zip": "application/zip",
};
const BETA_LABEL = /^\d+\.\d+\.\d+-beta\.[1-9]\d*$/;
const SAFE_NAME = /^[\w.-]+$/;

function escapeHtml(text) {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
}

export function renderIndexHtml(platform, label, fileNames) {
  const title = `Capy Canvas ${label} (${PLATFORMS[platform].name} beta)`;
  const items = fileNames.map((name) => {
    const url = `${DOWNLOADS_ORIGIN}/beta-downloads/${platform}/${name}`;
    return `<li><a href="${escapeHtml(url)}">${escapeHtml(name)}</a></li>`;
  }).join("\n");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="robots" content="noindex">
<title>${escapeHtml(title)}</title>
</head>
<body>
<h1>${escapeHtml(title)}</h1>
<ul>
${items}
</ul>
</body>
</html>
`;
}

export async function publishBetaDownloads(platform, label, filePaths, webDir, ops = {}) {
  if (!(platform in PLATFORMS)) throw new Error(`Unsupported beta downloads platform: ${platform}`);
  if (!BETA_LABEL.test(label)) throw new Error(`Invalid beta label: ${label}`);
  if (!filePaths.length) throw new Error("Provide at least one file to publish");
  if (!webDir) throw new Error("Set CAPYCANVAS_WEB to a capycanvas-web checkout");

  const put = ops.putObject ?? putObject;
  const allow = ops.allowDownloads ?? allowDownloads;
  const prune = ops.prunePrefix ?? ((prefix, keep) => prunePrefix(prefix, keep, {
    listKeys: ops.listKeys ?? listKeys,
    deleteObject: ops.deleteObject ?? deleteObject,
  }));

  const prefix = `beta-downloads/${platform}/`;
  const names = [];
  const keepKeys = [];
  for (const filePath of filePaths) {
    if (!statSync(filePath).isFile()) throw new Error(`Not a file: ${filePath}`);
    const name = basename(filePath);
    if (!SAFE_NAME.test(name) || name === "index.html") throw new Error(`Invalid beta asset name: ${name}`);
    if (names.includes(name)) throw new Error(`Duplicate beta asset name: ${name}`);
    names.push(name);
    const key = `${prefix}${name}`;
    keepKeys.push(key);
    const contentType = CONTENT_TYPES[extname(name)] ?? "application/octet-stream";
    await put(key, filePath, { contentType, cacheControl: "public, max-age=31536000, immutable" });
    if (PLATFORMS[platform].latest) {
      const versioned = `capycanvas-${label}-`;
      if (!name.startsWith(versioned)) throw new Error(`Beta asset ${name} does not start with ${versioned}`);
      const latestKey = `${prefix}capycanvas-beta-${name.slice(versioned.length)}`;
      keepKeys.push(latestKey);
      await put(latestKey, filePath, { contentType, cacheControl: "no-cache" });
    }
  }

  allow(webDir);

  const indexKey = `${prefix}index.html`;
  keepKeys.push(indexKey);
  const workDir = mkdtempSync(join(tmpdir(), "capy-beta-index-"));
  try {
    const indexPath = join(workDir, "index.html");
    writeFileSync(indexPath, renderIndexHtml(platform, label, names));
    await put(indexKey, indexPath, {
      contentType: "text/html; charset=utf-8",
      cacheControl: "public, max-age=300",
    });
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  const deleted = await prune(prefix, keepKeys);
  allow(webDir);
  return { uploaded: keepKeys, deleted };
}

if (import.meta.main) {
  const [platform, label, ...files] = process.argv.slice(2);
  if (!platform || !label || !files.length) {
    console.error("Usage: publish_beta_downloads.mjs <android|windows|mac> <label> <file>...");
    process.exit(2);
  }
  const result = await publishBetaDownloads(platform, label, files, process.env.CAPYCANVAS_WEB);
  console.log(`Published ${result.uploaded.length} objects for ${platform} (${result.deleted.length} removed)`);
}
