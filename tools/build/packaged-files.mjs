import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, extname, join, posix, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { collectDependencyNotices } from "./dependency-notices.mjs";

export const PACKAGED_MANIFEST_SCHEMA = 1;
export const CREDITS_SCHEMA = 1;
export const PACKAGED_MANIFEST_NAME = "packaged-files.json";
export const CREDITS_FILE_NAME = "credits.json";
export const SELECTION_MODEL_FILE_NAME = "models/selection.bin";
export const SELECTION_MODEL_REPO_PATH = "assets/models/selection.bin";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

function defaultAssetFiles(root) {
  const modelPath = join(root, SELECTION_MODEL_REPO_PATH);
  if (!existsSync(modelPath)) {
    throw new Error(`Missing packaged selection model: ${modelPath}`);
  }
  return [{ name: SELECTION_MODEL_FILE_NAME, sourcePath: modelPath }];
}

export function browserFiles(root = REPO_ROOT) {
  const pictures = ["tips", "textures"].flatMap((folder) => {
    const source = join(root, "assets/brushes", folder);
    return listFilesRecursive(source).filter((file) => file.endsWith(".png"))
      .map((file) => ({ name: `brushes/${folder}/${file}`, sourcePath: join(source, file) }));
  });
  const font = "NotoSansCJK-VF-Subset.otf";
  return [...pictures, { name: `interface/${font}`, sourcePath: join(root, "crates/layer-ui-kit/fonts/noto-sans-cjk", font) }];
}

export function sha256Hex(data) {
  return createHash("sha256").update(data).digest("hex");
}

export function validatePackagedName(name) {
  if (typeof name !== "string" || name.length === 0) {
    throw new Error("Packaged file name must be a non-empty string");
  }
  if (name.startsWith("/") || name.endsWith("/") || name.includes("\\") || /[\x00-\x1f\x7f]/.test(name)) {
    throw new Error(`Invalid packaged file name: ${name}`);
  }
  const segments = name.split("/");
  if (segments.some((segment) => segment.length === 0 || segment === "." || segment === "..")) {
    throw new Error(`Invalid packaged file path segments: ${name}`);
  }
  return name;
}

class TextPool {
  constructor() {
    this.texts = [];
    this.index = new Map();
  }

  intern(raw) {
    const text = normalizeLineEndings(String(raw ?? "")).trim();
    if (!text) return null;
    let id = this.index.get(text);
    if (id === undefined) {
      id = this.texts.length;
      this.texts.push(text);
      this.index.set(text, id);
    }
    return id;
  }
}

function normalizeLineEndings(text) {
  return text.replaceAll("\r\n", "\n").replaceAll("\r", "\n");
}

function decodeHtmlEntities(text) {
  return text
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&amp;", "&")
    .replaceAll("&quot;", '"')
    .replaceAll("&#34;", '"')
    .replaceAll("&#39;", "'")
    .replaceAll("&#60;", "<")
    .replaceAll("&#62;", ">")
    .replaceAll("&#x27;", "'")
    .replace(/&#(\d+);/g, (_, code) => String.fromCodePoint(Number(code)))
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex) => String.fromCodePoint(parseInt(hex, 16)));
}

function htmlToPlainText(html) {
  return decodeHtmlEntities(
    html
      .replace(/<script[\s\S]*?<\/script>|<style[\s\S]*?<\/style>/gi, "")
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<\/(p|div|li|h[1-6]|pre|ul|ol|tr)>/gi, "\n")
      .replace(/<[^>]+>/g, ""),
  )
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function parseMarkdownSections(markdown) {
  const lines = normalizeLineEndings(markdown).split("\n");
  const sections = [];
  let current = null;
  let inFence = false;
  for (const line of lines) {
    if (line.trim().startsWith("```")) inFence = !inFence;
    if (!inFence && line.startsWith("## ")) {
      if (current) sections.push(current);
      current = { heading: line.slice(3).trim(), bodyLines: [] };
    } else if (current) {
      current.bodyLines.push(line);
    }
  }
  if (current) sections.push(current);
  return sections;
}

function splitHeading(heading) {
  const dash = heading.indexOf(" — ");
  if (dash >= 0) {
    return {
      name: heading.slice(0, dash).trim(),
      license: heading.slice(dash + 3).trim(),
    };
  }
  return { name: heading.trim(), license: "" };
}

function isFontSection(name, license) {
  return /Open Font License|OFL/i.test(license) || /\b(Adwaita Sans|Noto Sans)\b/.test(name);
}

function cleanInlineMarkdown(line) {
  return line
    .replace(/\[([^\]]+)\]\(([^)]+)\)/g, "$1 ($2)")
    .replaceAll("`", "");
}

export function cleanNoticeMarkdown(markdown) {
  const out = [];
  let inFence = false;
  for (const line of normalizeLineEndings(markdown).split("\n")) {
    if (line.trim().startsWith("```")) {
      inFence = !inFence;
      continue;
    }
    if (inFence) {
      out.push(line);
      continue;
    }
    const trimmed = line.trim();
    if (/^\|\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|$/.test(trimmed)) {
      continue;
    }
    if (trimmed.startsWith("|") && trimmed.endsWith("|") && trimmed.length >= 2) {
      const cells = trimmed
        .slice(1, -1)
        .split("|")
        .map((cell) => cleanInlineMarkdown(cell.trim()))
        .filter(Boolean);
      out.push(cells.join(" · "));
      continue;
    }
    out.push(cleanInlineMarkdown(line));
  }
  return out.join("\n").trim();
}

export function parseThirdPartyNotices(markdown) {
  const fonts = [];
  const openSource = [];
  for (const section of parseMarkdownSections(markdown)) {
    const body = cleanNoticeMarkdown(section.bodyLines.join("\n"));
    if (!body) continue;
    const { name, license } = splitHeading(section.heading);
    const entry = {
      name,
      version: null,
      author: "",
      license,
      texts: [body],
    };
    if (isFontSection(name, license)) {
      fonts.push(entry);
    } else {
      openSource.push(entry);
    }
  }
  return { fonts, openSource };
}

export function parseRustToolchainNotices(html, rustVersion = null) {
  const titleMatch = html.match(/<title>([\s\S]*?)<\/title>/i);
  const rawTitle = titleMatch ? htmlToPlainText(titleMatch[1]) : "The Rust Toolchain";
  const name = rawTitle.replace(/^Copyright notices for\s+/i, "").trim() || "The Rust Toolchain";
  const blocks = [];
  const seen = new Map();
  let currentCrate = "";
  const tokenRe = /<h3[^>]*>([\s\S]*?)<\/h3>|<details>\s*<summary>([\s\S]*?)<\/summary>\s*<pre>([\s\S]*?)<\/pre>\s*<\/details>/gi;
  const shortened = html.replace(tokenRe, (full, h3, summary, pre) => {
    if (h3 !== undefined) {
      currentCrate = htmlToPlainText(h3).replace(/^📦\s*/, "").replace(/-(\d+\.\d+\.\d+.*)$/, " $1").trim();
      return full;
    }
    const summaryName = htmlToPlainText(summary).trim();
    const raw = normalizeLineEndings(decodeHtmlEntities(pre)).trim();
    const key = raw.replace(/\s+/g, " ");
    let body;
    if (seen.has(key)) {
      const first = seen.get(key);
      body = first.crate ? `Same text as ${first.summary} under ${first.crate}.` : `Same text as ${first.summary}.`;
    } else {
      seen.set(key, { summary: summaryName, crate: currentCrate });
      body = raw;
    }
    const id = blocks.length;
    blocks.push(body);
    return `<p>${summaryName}</p>\n<p>\x00RUSTBLOCK${id}\x00</p>`;
  });
  const text = htmlToPlainText(shortened).replace(/\x00RUSTBLOCK(\d+)\x00/g, (_, id) => blocks[Number(id)]);
  return {
    name,
    version: rustVersion,
    author: "The Rust Project Developers",
    license: "Apache-2.0 OR MIT",
    texts: [text],
  };
}

function listFilesRecursive(dir, prefix = "") {
  const found = [];
  for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name, "en"))) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      found.push(...listFilesRecursive(join(dir, entry.name), rel));
    } else if (entry.isFile()) {
      found.push(rel);
    }
  }
  return found;
}

function splitOpenFontLicense(text) {
  return normalizeLineEndings(text).split(/\n(?=-{20,}\nSIL OPEN FONT LICENSE)/);
}

export function bundledFonts(root = REPO_ROOT) {
  const packed = join(root, "assets/fonts/library");
  const licenses = join(root, "assets/fonts/licenses");
  const { fonts } = JSON.parse(readFileSync(join(root, "crates/font-library/data/library.json"), "utf8"));
  const credits = new Map(JSON.parse(readFileSync(join(licenses, "credits.json"), "utf8")).map((credit) => [credit.font, credit]));
  const files = listFilesRecursive(packed).map((file) => ({ name: `fonts/${file}`, sourcePath: join(packed, file) }));
  const notices = fonts.filter((font) => credits.has(font.id)).map((font) => {
    const { version, author, license, notice, texts } = credits.get(font.id);
    const terms = texts.map((text) => splitOpenFontLicense(readFileSync(join(licenses, `${text}.txt`), "utf8")));
    return {
      name: font.name,
      version,
      author,
      license,
      files: font.faces.flatMap((face) => face.packed ? [`fonts/${face.packed.file}`] : []),
      texts: [notice.join("\n"), ...terms.map(([header]) => header), ...terms.flatMap(([, ...license]) => license)],
    };
  });
  return { files, notices };
}

export function normalizeFontNotices(fontNotices = [], bundledFontFiles = []) {
  const covered = new Set();
  const normalized = fontNotices.map((entry) => {
    if (!entry || typeof entry.name !== "string" || !entry.name.trim()) {
      throw new Error("Font credit entry is missing its name");
    }
    if (typeof entry.license !== "string" || !entry.license.trim()) {
      throw new Error(`Font credit "${entry.name}" is missing its license name`);
    }
    for (const file of entry.files || []) {
      covered.add(validatePackagedName(file));
    }
    const rawTexts = Array.isArray(entry.texts)
      ? entry.texts
      : typeof entry.text === "string"
        ? [entry.text]
        : [];
    const texts = rawTexts.map((text) => String(text ?? "").trim()).filter(Boolean);
    if (texts.length === 0) {
      throw new Error(`Font credit "${entry.name}" has no verbatim notice or license text`);
    }
    return {
      name: entry.name.trim(),
      version: entry.version ? String(entry.version).trim() : null,
      author: String(entry.author || "").trim(),
      license: entry.license.trim(),
      texts,
    };
  });

  const missing = bundledFontFiles.filter((file) => !covered.has(file));
  if (missing.length > 0) {
    throw new Error(`Missing font notice for bundled font(s): ${missing.join(", ")}`);
  }
  return normalized;
}

function internEntry(entry, pool) {
  const texts = [];
  for (const item of entry.texts || []) {
    const id = pool.intern(item);
    if (id !== null && !texts.includes(id)) texts.push(id);
  }
  return {
    name: entry.name,
    version: entry.version || null,
    author: entry.author || "",
    license: entry.license || "",
    texts,
  };
}

function sortCredits(entries) {
  return [...entries].sort((a, b) => {
    const byName = a.name.localeCompare(b.name, "en", { sensitivity: "base" });
    if (byName !== 0) return byName;
    return String(a.version || "").localeCompare(String(b.version || ""), "en");
  });
}

export function buildCreditsDocument({
  thirdPartyMarkdown,
  cargoEntries = [],
  rustNoticesHtml = null,
  rustVersion = null,
  fonts = { files: [], notices: [] },
  extraOpenSource = [],
}) {
  const pool = new TextPool();
  const thirdParty = thirdPartyMarkdown ? parseThirdPartyNotices(thirdPartyMarkdown) : { fonts: [], openSource: [] };
  const validatedBundledFonts = normalizeFontNotices(fonts.notices, fonts.files.map((file) => file.name));

  const fontEntries = sortCredits([...thirdParty.fonts, ...validatedBundledFonts]).map((entry) => internEntry(entry, pool));

  const cargoMap = new Map();
  for (const item of cargoEntries) {
    if (!item || !item.name) throw new Error("Cargo credit entry is missing its name");
    if (!item.license) throw new Error(`Cargo crate "${item.name}" has no license`);
    const texts = (item.texts || []).map((text) => String(text ?? "").trim()).filter(Boolean);
    if (texts.length === 0) {
      throw new Error(`Cargo crate "${item.name}" has no license notice text`);
    }
    const key = `${item.name}\0${item.version || ""}`;
    const existing = cargoMap.get(key);
    if (existing) {
      for (const lic of String(item.license).split(" + ")) {
        if (lic && !existing.licenseParts.includes(lic)) existing.licenseParts.push(lic);
      }
      if (!existing.author && item.author) existing.author = item.author;
      existing.texts.push(...texts);
    } else {
      cargoMap.set(key, {
        name: item.name,
        version: item.version || null,
        author: String(item.author || "").trim(),
        licenseParts: String(item.license).split(" + ").filter(Boolean),
        texts: [...texts],
      });
    }
  }
  const normalizedCargo = [...cargoMap.values()].map((entry) => ({
    name: entry.name,
    version: entry.version,
    author: entry.author,
    license: entry.licenseParts.join(" + "),
    texts: entry.texts,
  }));

  const rustEntry = rustNoticesHtml ? [parseRustToolchainNotices(rustNoticesHtml, rustVersion)] : [];
  const openSourceEntries = sortCredits([
    ...thirdParty.openSource,
    ...rustEntry,
    ...extraOpenSource,
    ...normalizedCargo,
  ]).map((entry) => internEntry(entry, pool));

  return {
    schema: CREDITS_SCHEMA,
    fonts: fontEntries,
    open_source: openSourceEntries,
    texts: pool.texts,
  };
}

export function writePackagedFiles({
  outputDir,
  files,
  contentHashedPaths = false,
  manifestDir = outputDir,
}) {
  const entries = new Map();
  const writtenPaths = [];

  for (const file of files) {
    const name = validatePackagedName(file.name);
    if (entries.has(name)) {
      throw new Error(`Duplicate packaged file entry: ${name}`);
    }
    const data = file.data !== undefined
      ? (Buffer.isBuffer(file.data) ? file.data : Buffer.from(file.data))
      : readFileSync(file.sourcePath);
    const sha256 = sha256Hex(data);
    const size = data.length;
    const relPath = contentHashedPaths
      ? posix.join("packaged", `${sha256}${extname(name).toLowerCase()}`)
      : name;
    const dest = join(outputDir, relPath);
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, data);
    writtenPaths.push(relPath);
    entries.set(name, { path: relPath, size, sha256 });
  }

  const ordered = {};
  for (const name of [...entries.keys()].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))) {
    ordered[name] = entries.get(name);
  }
  const manifest = {
    schema: PACKAGED_MANIFEST_SCHEMA,
    files: ordered,
  };
  const manifestPath = join(manifestDir, PACKAGED_MANIFEST_NAME);
  mkdirSync(dirname(manifestPath), { recursive: true });
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n");
  return { manifest, manifestPath, writtenPaths };
}

export function writeTargetPackagedFiles({
  root,
  outputDir,
  manifestDir = outputDir,
  contentHashedPaths = false,
  licensing,
  rustNoticesPath = null,
  rustVersion = null,
  fonts = bundledFonts(),
  extraFiles = [],
}) {
  if (!licensing || !Array.isArray(licensing.licenses)) {
    throw new Error("Target dependency licensing data is required");
  }
  const thirdPartyPath = join(root, "THIRD_PARTY_NOTICES.md");
  if (!existsSync(thirdPartyPath)) {
    throw new Error(`Missing third-party notices: ${thirdPartyPath}`);
  }
  const thirdPartyMarkdown = readFileSync(thirdPartyPath, "utf8");
  const rustNoticesHtml = rustNoticesPath ? readFileSync(rustNoticesPath, "utf8") : null;
  const cargoEntries = collectDependencyNotices(licensing.licenses);
  const credits = buildCreditsDocument({
    thirdPartyMarkdown,
    cargoEntries,
    rustNoticesHtml,
    rustVersion,
    fonts,
  });
  const creditsBytes = Buffer.from(JSON.stringify(credits) + "\n");
  const result = writePackagedFiles({
    outputDir,
    manifestDir,
    contentHashedPaths,
    files: [{ name: CREDITS_FILE_NAME, data: creditsBytes }, ...fonts.files, ...defaultAssetFiles(root), ...extraFiles],
  });
  return { credits, ...result };
}

function readCargoTomlAuthors(tomlText) {
  let inPackage = false;
  let collecting = false;
  let buffer = "";
  for (const rawLine of normalizeLineEndings(tomlText).split("\n")) {
    const line = rawLine.trim();
    if (!collecting) {
      if (line.startsWith("[")) {
        inPackage = line === "[package]";
        continue;
      }
      if (!inPackage) continue;
      const match = line.match(/^authors\s*=\s*(\[.*)$/);
      if (!match) continue;
      buffer = match[1];
      collecting = true;
    } else {
      buffer += " " + line;
    }
    if (collecting && buffer.includes("]")) {
      const end = buffer.indexOf("]");
      const arrayBody = buffer.slice(1, end);
      const authors = [...arrayBody.matchAll(/"((?:\\.|[^"\\])*)"/g)]
        .map((m) => m[1].replace(/\\"/g, '"').replace(/\s*<[^>]*>/g, "").trim())
        .filter(Boolean);
      return authors.join(", ");
    }
  }
  return "";
}

export function writeWindowsNoticePackagedFiles({
  root = REPO_ROOT,
  noticesDir,
  outputDir,
  rustVersion = null,
  fonts = bundledFonts(),
}) {
  const thirdPartyPath = join(noticesDir, "CapyCanvas", "THIRD_PARTY_NOTICES.md");
  if (!existsSync(thirdPartyPath)) {
    throw new Error(`Missing third-party notices: ${thirdPartyPath}`);
  }
  const thirdPartyMarkdown = readFileSync(thirdPartyPath, "utf8");
  const depsPath = join(noticesDir, "Cargo-dependencies.json");
  if (!existsSync(depsPath)) {
    throw new Error(`Missing Cargo dependency manifest: ${depsPath}`);
  }
  const deps = JSON.parse(readFileSync(depsPath, "utf8"));
  const cargoEntries = (Array.isArray(deps) ? deps : [deps]).map((dep) => {
    const key = `${dep.name}-${dep.version}`;
    const crateDir = join(noticesDir, "Cargo", key);
    if (!existsSync(crateDir)) {
      throw new Error(`Missing Cargo notice directory for ${key}`);
    }
    let author = "";
    const texts = [];
    for (const rel of listFilesRecursive(crateDir)) {
      const fullPath = join(crateDir, rel);
      if (rel === "Cargo.toml.orig" || rel === "Cargo.toml") {
        if (!author) author = readCargoTomlAuthors(readFileSync(fullPath, "utf8"));
        continue;
      }
      const text = readFileSync(fullPath, "utf8").trim();
      if (text) texts.push(text);
    }
    if (texts.length === 0) {
      throw new Error(`Cargo crate "${dep.name}" (${dep.version}) has no license notice text`);
    }
    return {
      name: dep.name,
      version: dep.version,
      author,
      license: dep.license,
      texts,
    };
  });

  const extraOpenSource = [];
  const nugetDir = join(noticesDir, "NuGet");
  if (existsSync(nugetDir)) {
    for (const entry of readdirSync(nugetDir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name, "en"))) {
      if (!entry.isDirectory()) continue;
      const pkgDir = join(nugetDir, entry.name);
      const texts = listFilesRecursive(pkgDir)
        .map((rel) => readFileSync(join(pkgDir, rel), "utf8").trim())
        .filter(Boolean);
      if (texts.length === 0) {
        throw new Error(`NuGet package "${entry.name}" has no notice text`);
      }
      extraOpenSource.push({
        name: entry.name,
        version: null,
        author: "",
        license: "NuGet package notice",
        texts,
      });
    }
  }

  const vcppDir = join(noticesDir, "VisualCpp");
  if (existsSync(vcppDir)) {
    extraOpenSource.push({
      name: "Microsoft Visual C++ Redistributable",
      version: null,
      author: "Microsoft Corporation",
      license: "Microsoft Software License Terms",
      texts: [
        readFileSync(join(vcppDir, "Redist.txt"), "utf8").trim(),
        "Third-party notices: Notices\\VisualCpp\\ThirdPartyNotices.txt in the Capy Canvas folder.",
      ],
    });
  }

  const rustPath = join(noticesDir, "Rust", "COPYRIGHT-library.html");
  const rustNoticesHtml = existsSync(rustPath) ? readFileSync(rustPath, "utf8") : null;

  const credits = buildCreditsDocument({
    thirdPartyMarkdown,
    cargoEntries,
    rustNoticesHtml,
    rustVersion,
    fonts,
    extraOpenSource,
  });
  const creditsBytes = Buffer.from(JSON.stringify(credits) + "\n");
  const result = writePackagedFiles({
    outputDir,
    files: [{ name: CREDITS_FILE_NAME, data: creditsBytes }, ...fonts.files, ...defaultAssetFiles(root)],
  });
  return { credits, ...result };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  let noticesDir = null;
  let outputDir = null;
  let rustVersion = null;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--browser") {
      writePackagedFiles({ outputDir: resolve(args[++i]), files: browserFiles() });
      process.exit();
    } else if (args[i] === "--from-windows-notices") noticesDir = args[++i];
    else if (args[i] === "--out") outputDir = args[++i];
    else if (args[i] === "--rust-version") rustVersion = args[++i] || null;
    else throw new Error(`Unknown argument: ${args[i]}`);
  }
  if (!noticesDir || !outputDir) {
    throw new Error("Usage: node tools/build/packaged-files.mjs --from-windows-notices <noticesDir> --out <packagedDir> [--rust-version <ver>]");
  }
  const { credits, manifestPath } = writeWindowsNoticePackagedFiles({
    noticesDir,
    outputDir,
    rustVersion,
  });
  console.log(`Wrote ${manifestPath} (${credits.fonts.length} font credits, ${credits.open_source.length} open source credits).`);
}
