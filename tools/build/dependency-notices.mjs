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

export function dependencyNotices(licenses) {
  return licenses.map((license) => {
    // Workspace licensing is included separately with the branding exception.
    // Patched third-party crates are local paths too and retain their notices.
    let crates = license.used_by.map((used) => used.crate).filter((crate) => crate.source
      || (crate.manifest_path && resolve(crate.manifest_path).startsWith(join(root, "vendor") + sep)));
    let original = "";
    for (const [name, version, id, prefix, files] of sourceNotices) {
      if (license.id !== id) continue;
      for (const crate of crates.filter(crate => crate.name === name)) {
        if (crate.version !== version || !crate.manifest_path)
          throw new Error(`Revalidate the original ${name} source notice for this release`);
        const notices = new Set(files.map(file => readFileSync(join(dirname(crate.manifest_path), file), "utf8")
          .split("\n\n").find(block => block.startsWith(prefix))));
        if (notices.has(undefined)) throw new Error(`Original ${name} source notice moved`);
        original += `<section><h2>${escape(name)} ${escape(version)} copyright</h2><pre>${escape([...notices].join("\n\n"))}</pre></section>`;
      }
    }
    // These published archives have no notices, and cargo-about cannot fetch a
    // git clarification for them. Preserve the exact upstream notice, checked
    // against the recorded publication revision.
    if (!license.source_path) {
      const zune = ["MIT OR Apache-2.0 OR Zlib", "Zlib License", "https://github.com/etemesi254/zune-image/blob/%s/LICENSE-ZLIB", "tools/build/licenses/zune-core-0.4.12-ZLIB.txt", "7fa429541e55b1509909e058f2d21a37467e4958ec713b357f6e0cf9dc4ee352"];
      const objc2 = ["MIT", "MIT License", "https://github.com/madsmtm/objc2/blob/%s/LICENSE.txt", "tools/build/licenses/objc2-0.5.3-MIT.txt", "e353f37b12aefbb9f9b29490e837cfee05d9bda70804b3562839a3285c1df1e5"];
      const pinned = [
        ["zune-core", "0.4.12", "f8fbb123d5ed04441e8324a555bfcda0cb1bd28f", zune],
        ["zune-inflate", "0.2.54", "69502ce83fdfecdd0beefd677e2abb3781b29d98", zune],
        ["objc-sys", "0.3.5", "4fc083f1c6d6784577e38b0ee8dbd344481e2fd2", objc2],
        ["objc2", "0.5.3", "5237cbf081d04ef75a1f6a207b4018e7c1ae7438", objc2],
        ["objc2-foundation", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2],
        ["objc2-app-kit", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2],
        ["objc2-ui-kit", "0.2.2", "e282618be4c3a3b9542957e0c8540e9588472ce8", objc2],
      ];
      for (const [name, version, revision, [declared, heading, url, file, checksum]] of pinned) {
        const missing = crates.filter(crate => crate.name === name);
        if (!missing.length) continue;
        if (missing.some(crate => crate.version !== version || crate.license !== declared))
          throw new Error(`Revalidate the original ${name} notice for this release`);
        const notice = readFileSync(join(root, file));
        if (digest(notice).digest("hex") !== checksum)
          throw new Error(`Original ${name} notice checksum differs`);
        const source = url.replace("%s", revision);
        original += `<section><h2>${heading}</h2><p>${name} ${version} · <a href="${source}">Original notice</a></p><pre>${escape(notice.toString("utf8"))}</pre></section>`;
        crates = crates.filter(crate => crate.name !== name);
      }
    }
    if (!crates.length) return original;
    if (!license.source_path || /<year>|<copyright holders>/i.test(license.text))
      throw new Error(`Missing original license notice: ${crates.map((crate) => crate.name).join(", ")}`);
    return original + `<section><h2>${escape(license.name)}</h2><ul>${crates.map((crate) => `<li>${escape(crate.name)} ${escape(crate.version)}</li>`).join("")}</ul><pre>${escape(license.text)}</pre></section>`;
  }).join("\n");
}
