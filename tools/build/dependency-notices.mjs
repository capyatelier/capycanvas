// Shared build-time rendering of exact Rust dependency license notices.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const digest = data => createHash("sha256").update(data);
const escape = text => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

const sourceNotices = [
  ["cesu8", "1.1.0", "MIT", "// Copyright", ["src/lib.rs"]],
  ["accesskit", "0.25.2", "BSD-3-Clause", "// Derived from", ["src/lib.rs"]],
  ["accesskit_consumer", "0.39.2", "BSD-3-Clause", "// Derived from", ["src/node.rs", "src/iterators.rs"]],
  ["accesskit_android", "0.9.1", "BSD-3-Clause", "// Derived from", ["src/node.rs", "src/adapter.rs", "src/event.rs"]],
  ["accesskit_android", "0.9.1", "MIT", "// Derived from", ["src/inject.rs"]],
  ["accesskit_atspi_common", "0.21.1", "BSD-3-Clause", "// Derived from", ["src/adapter.rs", "src/node.rs"]],
  ["accesskit_unix", "0.24.1", "MIT", "// Derived from", ["src/executor.rs"]],
  ["accesskit_windows", "0.35.2", "BSD-3-Clause", "// Derived from", ["src/node.rs"]],
  ["accesskit_macos", "0.27.2", "BSD-3-Clause", "// Derived from", ["src/node.rs"]],
  ["accesskit_ios", "0.2.2", "BSD-3-Clause", "// Derived from", ["src/adapter.rs", "src/node.rs"]],
];

const zunePinned = ["MIT OR Apache-2.0 OR Zlib", "Zlib License", "https://github.com/etemesi254/zune-image/blob/%s/LICENSE-ZLIB", "tools/build/licenses/zune-core-0.4.12-ZLIB.txt", "7fa429541e55b1509909e058f2d21a37467e4958ec713b357f6e0cf9dc4ee352"];
const objc2Pinned = ["MIT", "MIT License", "https://github.com/madsmtm/objc2/blob/%s/LICENSE.txt", "tools/build/licenses/objc2-0.5.3-MIT.txt", "e353f37b12aefbb9f9b29490e837cfee05d9bda70804b3562839a3285c1df1e5"];
const pinnedNotices = [
  ["zune-core", "0.4.12", "f8fbb123d5ed04441e8324a555bfcda0cb1bd28f", zunePinned],
  ["zune-inflate", "0.2.54", "69502ce83fdfecdd0beefd677e2abb3781b29d98", zunePinned],
  ["objc-sys", "0.3.5", "4fc083f1c6d6784577e38b0ee8dbd344481e2fd2", objc2Pinned],
  ["objc2", "0.5.3", "5237cbf081d04ef75a1f6a207b4018e7c1ae7438", objc2Pinned],
  ["objc2-foundation", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2Pinned],
  ["objc2-app-kit", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2Pinned],
  ["objc2-ui-kit", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2Pinned],
];

function formatCrateAuthors(authors) {
  if (!Array.isArray(authors) || authors.length === 0) return "";
  return authors
    .map((entry) => String(entry).replace(/\s*<[^>]*>/g, "").trim())
    .filter(Boolean)
    .join(", ");
}

function resolveLicenseSections(licenses) {
  return licenses.map((license) => {
    let crates = license.used_by.map((used) => used.crate).filter((crate) => crate.source
      || (crate.manifest_path && resolve(crate.manifest_path).startsWith(join(root, "vendor") + sep)));
    const sourceSections = [];
    for (const [name, version, id, prefix, files] of sourceNotices) {
      if (license.id !== id) continue;
      for (const crate of crates.filter((c) => c.name === name)) {
        if (crate.version !== version || !crate.manifest_path) {
          throw new Error(`Revalidate the original ${name} source notice for this release`);
        }
        const notices = new Set(files.map((file) => readFileSync(join(dirname(crate.manifest_path), file), "utf8")
          .split("\n\n").find((block) => block.startsWith(prefix))));
        if (notices.has(undefined)) throw new Error(`Original ${name} source notice moved`);
        sourceSections.push({ crate, text: [...notices].join("\n\n"), licenseName: license.name || license.id });
      }
    }
    const pinnedSections = [];
    if (!license.source_path) {
      for (const [name, version, revision, [declared, heading, url, file, checksum]] of pinnedNotices) {
        const missing = crates.filter((crate) => crate.name === name);
        if (!missing.length) continue;
        if (missing.some((crate) => crate.version !== version || crate.license !== declared)) {
          throw new Error(`Revalidate the original ${name} notice for this release`);
        }
        const notice = readFileSync(join(root, file));
        if (digest(notice).digest("hex") !== checksum) {
          throw new Error(`Original ${name} notice checksum differs`);
        }
        const source = url.replace("%s", revision);
        pinnedSections.push({
          crates: missing,
          name,
          version,
          heading,
          source,
          text: notice.toString("utf8"),
        });
        crates = crates.filter((crate) => crate.name !== name);
      }
    }
    if (crates.length && (!license.source_path || /<year>|<copyright holders>/i.test(license.text))) {
      throw new Error(`Missing original license notice: ${crates.map((crate) => crate.name).join(", ")}`);
    }
    return { license, crates, sourceSections, pinnedSections };
  });
}

export function collectDependencyNotices(licenses) {
  const entries = [];
  for (const { license, crates, sourceSections, pinnedSections } of resolveLicenseSections(licenses)) {
    for (const section of sourceSections) {
      entries.push({
        name: section.crate.name,
        version: section.crate.version,
        author: formatCrateAuthors(section.crate.authors),
        license: section.crate.license || section.licenseName,
        texts: [section.text],
      });
    }
    for (const pinned of pinnedSections) {
      for (const crate of pinned.crates) {
        entries.push({
          name: crate.name,
          version: crate.version,
          author: formatCrateAuthors(crate.authors),
          license: pinned.heading,
          texts: [`Original notice: ${pinned.source}`, pinned.text],
        });
      }
    }
    for (const crate of crates) {
      entries.push({
        name: crate.name,
        version: crate.version,
        author: formatCrateAuthors(crate.authors),
        license: license.name || crate.license || license.id || "",
        texts: [license.text],
      });
    }
  }
  return entries;
}

export function dependencyNotices(licenses) {
  return resolveLicenseSections(licenses).map(({ license, crates, sourceSections, pinnedSections }) => {
    let original = "";
    for (const section of sourceSections) {
      original += `<section><h2>${escape(section.crate.name)} ${escape(section.crate.version)} copyright</h2><pre>${escape(section.text)}</pre></section>`;
    }
    for (const pinned of pinnedSections) {
      original += `<section><h2>${pinned.heading}</h2><p>${pinned.name} ${pinned.version} · <a href="${pinned.source}">Original notice</a></p><pre>${escape(pinned.text)}</pre></section>`;
    }
    if (!crates.length) return original;
    return original + `<section><h2>${escape(license.name)}</h2><ul>${crates.map((crate) => `<li>${escape(crate.name)} ${escape(crate.version)}</li>`).join("")}</ul><pre>${escape(license.text)}</pre></section>`;
  }).join("\n");
}
