import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { join } from "node:path";

export const BUCKET = "capycanvas-downloads";
export const WRANGLER_VERSION = "4.160.0";

function cloudflareEnv() {
  const { CLOUDFLARE_API_TOKEN: token, CLOUDFLARE_ACCOUNT_ID: account } = process.env;
  if (!token || !account) {
    throw new Error("Set CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID");
  }
  return { token, account };
}

export async function listKeys(prefix, { fetchImpl = globalThis.fetch } = {}) {
  const { token, account } = cloudflareEnv();
  const keys = [];
  let cursor = "";
  do {
    const query = new URLSearchParams({ prefix, per_page: "1000", ...(cursor && { cursor }) });
    const response = await fetchImpl(
      `https://api.cloudflare.com/client/v4/accounts/${account}/r2/buckets/${BUCKET}/objects?${query}`,
      { headers: { authorization: `Bearer ${token}` } },
    );
    const body = await response.json();
    if (!body.success) {
      throw new Error(`Listing ${prefix} failed with ${response.status}: ${JSON.stringify(body.errors)}`);
    }
    keys.push(...body.result.map((object) => object.key));
    cursor = body.result_info?.is_truncated ? body.result_info.cursor : "";
  } while (cursor);
  return keys;
}

export function wrangler(args) {
  execFileSync("npx", ["--yes", `wrangler@${WRANGLER_VERSION}`, ...args], { stdio: "inherit" });
}

async function s3Env(fetchImpl) {
  const { token, account } = cloudflareEnv();
  const response = await fetchImpl(
    `https://api.cloudflare.com/client/v4/accounts/${account}/tokens/verify`,
    { headers: { authorization: `Bearer ${token}` } },
  );
  const body = await response.json();
  if (!body.success) {
    throw new Error(`Verifying the Cloudflare token failed with ${response.status}: ${JSON.stringify(body.errors)}`);
  }
  return {
    AWS_ACCESS_KEY_ID: body.result.id,
    AWS_SECRET_ACCESS_KEY: createHash("sha256").update(token).digest("hex"),
    AWS_ENDPOINT_URL: `https://${account}.r2.cloudflarestorage.com`,
    AWS_DEFAULT_REGION: "auto",
    AWS_REQUEST_CHECKSUM_CALCULATION: "when_required",
  };
}

export async function putObject(key, filePath, { contentType, cacheControl }, { fetchImpl = globalThis.fetch, run = execFileSync } = {}) {
  run("aws", ["s3", "cp", filePath, `s3://${BUCKET}/${key}`, "--only-show-errors", "--content-type", contentType, "--cache-control", cacheControl], {
    stdio: "inherit",
    env: { ...process.env, ...await s3Env(fetchImpl) },
  });
}

export function deleteObject(key) {
  wrangler(["r2", "object", "delete", `${BUCKET}/${key}`, "--remote"]);
}

export async function prunePrefix(prefix, keepKeys, ops = {}) {
  const list = ops.listKeys ?? listKeys;
  const del = ops.deleteObject ?? deleteObject;
  const keep = new Set(keepKeys);
  const existing = await list(prefix);
  const stale = existing.filter((key) => !keep.has(key));
  for (const key of stale) del(key);
  return stale;
}

export function allowDownloads(capycanvasWebDir) {
  execFileSync("node", [join(capycanvasWebDir, "site/scripts/allow-downloads.mjs")], { stdio: "inherit" });
}

if (import.meta.main) {
  const [command, prefix, ...keep] = process.argv.slice(2);
  if (command !== "prune" || !prefix) {
    console.error("Usage: cloudflare_r2.mjs prune <prefix> [keep-key...]");
    process.exit(2);
  }
  const deleted = await prunePrefix(prefix, keep);
  console.log(`Removed ${deleted.length} stale keys under ${prefix}`);
}
