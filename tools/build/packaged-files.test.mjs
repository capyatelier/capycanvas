import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { dependencyNotices } from "./dependency-notices.mjs";
import {
  CREDITS_FILE_NAME,
  PACKAGED_MANIFEST_NAME,
  SELECTION_MODEL_FILE_NAME,
  SELECTION_MODEL_REPO_PATH,
  browserFiles,
  buildCreditsDocument,
  bundledFonts,
  cleanNoticeMarkdown,
  normalizeFontNotices,
  parseRustToolchainNotices,
  parseThirdPartyNotices,
  sha256Hex,
  validatePackagedName,
  writePackagedFiles,
  writeTargetPackagedFiles,
  writeWindowsNoticePackagedFiles,
} from "./packaged-files.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const sampleFonts = {
  files: [{ name: "fonts/Sample.woff2", data: Buffer.from("woff2-sample") }],
  notices: [{ name: "Sample Sans", version: "1.0", author: "Sample Authors", license: "SIL Open Font License 1.1", files: ["fonts/Sample.woff2"], texts: ["Sample font license"] }],
};

function makeTempDir(prefix) {
  return mkdtempSync(join(tmpdir(), prefix));
}

function decodeHtml(text) {
  return text
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&amp;", "&")
    .replaceAll("&quot;", '"');
}

test("validatePackagedName rejects traversal, absolute, and control paths", () => {
  assert.equal(validatePackagedName("credits.json"), "credits.json");
  assert.equal(validatePackagedName("fonts/NotoSans-Regular.woff2"), "fonts/NotoSans-Regular.woff2");
  for (const bad of ["", "/abs", "dir/", "../escape", "a/../b", "a/./b", "a//b", "a\\b", "bad\0name"]) {
    assert.throws(() => validatePackagedName(bad), `expected ${JSON.stringify(bad)} to throw`);
  }
});

test("writePackagedFiles writes manifest with exact sha256 and supports content-hashed paths", () => {
  const dir = makeTempDir("capy-packaged-");
  try {
    const sample = Buffer.from('{"hello":"world"}\n');
    const plain = writePackagedFiles({
      outputDir: join(dir, "plain"),
      files: [{ name: "credits.json", data: sample }],
    });
    assert.equal(plain.manifest.schema, 1);
    assert.equal(plain.manifest.files["credits.json"].path, "credits.json");
    assert.equal(plain.manifest.files["credits.json"].size, sample.length);
    assert.equal(plain.manifest.files["credits.json"].sha256, sha256Hex(sample));

    const hashed = writePackagedFiles({
      outputDir: join(dir, "web"),
      contentHashedPaths: true,
      files: [{ name: "credits.json", data: sample }],
    });
    const expectedPath = `packaged/${sha256Hex(sample)}.json`;
    assert.equal(hashed.manifest.files["credits.json"].path, expectedPath);
    assert.deepEqual(readFileSync(join(dir, "web", expectedPath)), sample);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("font notices preserve every notice shape verbatim, omit files from credits.json, and fail if uncredited", () => {
  const oflText = "SIL OPEN FONT LICENSE Version 1.1\nFull verbatim license text.";
  const doc = buildCreditsDocument({
    thirdPartyMarkdown: "",
    fonts: { files: ["fonts/Sample.woff2", "fonts/Combo.woff2"].map((name) => ({ name })), notices: [
      {
        name: "Sample Sans",
        version: "1.2.0",
        author: "The Sample Authors",
        license: "SIL Open Font License 1.1",
        files: ["fonts/Sample.woff2"],
        texts: [
          "Copyright 2024 The Sample Authors, with Reserved Font Name 'Sample'.\nEmbedded font name table notice.",
          oflText,
        ],
      },
      {
        name: "Combo Display",
        version: "2.0",
        author: "",
        license: "Apache-2.0 + SIL Open Font License 1.1",
        files: ["fonts/Combo.woff2"],
        texts: [
          "Upstream Source A — Apache-2.0\nCopyright 2023 Upstream A",
          "Upstream Source B — SIL Open Font License 1.1\nCopyright 2023 Upstream B\n" + oflText,
        ],
      },
    ] },
  });

  assert.equal(doc.fonts.length, 2);
  const combo = doc.fonts.find((entry) => entry.name === "Combo Display");
  const sample = doc.fonts.find((entry) => entry.name === "Sample Sans");
  assert.ok(combo && sample);
  assert.deepEqual(Object.keys(sample).sort(), ["author", "license", "name", "texts", "version"]);
  assert.equal(sample.author, "The Sample Authors");
  assert.equal(combo.author, "");
  const sampleText = sample.texts.map((id) => doc.texts[id]).join("\n\n");
  assert.ok(sampleText.includes("Reserved Font Name 'Sample'"));
  assert.ok(sampleText.includes("Embedded font name table notice."));
  assert.ok(sampleText.includes(oflText));

  assert.throws(
    () => normalizeFontNotices([], ["fonts/Sample.woff2"]),
    /Missing font notice for bundled font\(s\): fonts\/Sample\.woff2/,
  );
  assert.throws(
    () => normalizeFontNotices([{ name: "Empty", license: "OFL-1.1", files: ["fonts/Sample.woff2"], texts: [] }], ["fonts/Sample.woff2"]),
    /no verbatim notice or license text/,
  );
  assert.throws(
    () => buildCreditsDocument({
      thirdPartyMarkdown: "",
      cargoEntries: [{ name: "uncredited", version: "0.1.0", author: "", license: "MIT", texts: [] }],
    }),
    /has no license notice text/,
  );
});

test("every font that comes with the app is packaged and credited with its version, authors and license text", () => {
  const licenses = join(root, "assets/fonts/licenses");
  const list = JSON.parse(readFileSync(join(licenses, "credits.json"), "utf8"));
  const library = JSON.parse(readFileSync(join(root, "crates/font-library/data/library.json"), "utf8"));
  const packed = library.fonts.filter((font) => font.faces.some((face) => face.packed));
  assert.deepEqual(list.map((credit) => credit.font).sort(), packed.map((font) => font.id).sort());
  assert.deepEqual([...new Set(list.flatMap((credit) => credit.texts))].map((text) => `${text}.txt`).sort(),
    readdirSync(licenses).filter((file) => file !== "credits.json").sort());

  const fonts = bundledFonts();
  const doc = buildCreditsDocument({ thirdPartyMarkdown: "", fonts });
  const shown = (name) => {
    const credit = doc.fonts.find((entry) => entry.name === name);
    return credit.texts.map((id) => doc.texts[id]).join("\n\n");
  };
  assert.equal(doc.fonts.length, packed.length);
  for (const { font, texts } of list) {
    const { name } = packed.find(({ id }) => id === font);
    const credit = doc.fonts.find((entry) => entry.name === name);
    assert.ok(credit.version && credit.author && credit.license, name);
    const terms = { "SIL Open Font License": "PERMISSION & CONDITIONS", "Apache License": "END OF TERMS AND CONDITIONS", "MIT License": "Permission is hereby granted, free of charge", "Creative Commons Attribution": "Section 3 -- License Conditions." };
    for (const [license, words] of Object.entries(terms)) {
      assert.ok(!credit.license.includes(license) || shown(name).includes(words), `${name}: ${license}`);
    }
    for (const text of texts) {
      for (const paragraph of readFileSync(join(licenses, `${text}.txt`), "utf8").replaceAll("\r\n", "\n").split(/\n\s*\n/)) {
        assert.ok(shown(name).includes(paragraph.trim()), `${name}: ${text}: ${paragraph}`);
      }
    }
  }
  assert.ok(!shown("Capy TroubleSide").includes("Copyright (c)"));

  const uncredited = { ...fonts, files: [...fonts.files, { name: "fonts/new-font.woff2" }] };
  assert.throws(() => buildCreditsDocument({ thirdPartyMarkdown: "", fonts: uncredited }), /Missing font notice for bundled font\(s\): fonts\/new-font\.woff2/);
});

test("only a browser package carries the brush pictures and the interface font beside the program", () => {
  const files = browserFiles(root);
  const names = files.map((file) => file.name);
  assert.ok(names.includes("interface/NotoSansCJK-VF-Subset.otf"));
  for (const folder of ["tips", "textures"])
    assert.equal(names.filter((name) => name.startsWith(`brushes/${folder}/`)).length, readdirSync(join(root, "assets/brushes", folder)).filter((name) => name.endsWith(".png")).length);
  const dir = makeTempDir("capy-browser-files-");
  try {
    const { manifest } = writePackagedFiles({ outputDir: dir, contentHashedPaths: true, files });
    for (const { name } of files) assert.match(manifest.files[name].path, /^packaged\/[0-9a-f]{64}\.(png|otf)$/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("every notice text from THIRD_PARTY_NOTICES.md, dependencyNotices, and Rust COPYRIGHT-library.html appears verbatim in credits.json", () => {
  const thirdPartyMarkdown = readFileSync(join(root, "THIRD_PARTY_NOTICES.md"), "utf8");
  const parsed = parseThirdPartyNotices(thirdPartyMarkdown);
  assert.ok(parsed.fonts.some((entry) => entry.name === "Adwaita Sans" && entry.license === "SIL Open Font License 1.1"));
  assert.ok(parsed.fonts.some((entry) => entry.name.includes("Noto Sans CJK")));
  assert.ok(parsed.openSource.some((entry) => entry.name === "Rust AV1 decoding" && entry.license === "BSD-2-Clause"));
  for (const { name, texts } of parsed.fonts) {
    assert.ok(texts.join("\n").includes("PERMISSION & CONDITIONS"), `${name} must carry its own license text`);
  }
  assert.ok(parsed.fonts.every((entry) => entry.author === ""));
  assert.ok(parsed.openSource.every((entry) => entry.author === ""));

  const sampleLicenses = [
    {
      id: "MIT",
      name: "MIT License",
      source_path: "LICENSE-MIT",
      text: "The MIT License (MIT)\nCopyright (c) Example Crate Authors\nPermission is hereby granted, free of charge.",
      used_by: [
        {
          crate: {
            name: "example-crate",
            version: "1.2.3",
            authors: ["Alice Example <alice@example.org>", "Bob Builder <>"],
            license: "MIT",
            source: "registry+https://github.com/rust-lang/crates.io-index",
          },
        },
        {
          crate: {
            name: "no-author-crate",
            version: "0.4.0",
            authors: [],
            license: "MIT",
            source: "registry+https://github.com/rust-lang/crates.io-index",
          },
        },
      ],
    },
    {
      id: "Zlib",
      name: "Zlib License",
      source_path: null,
      text: "",
      used_by: [
        {
          crate: {
            name: "zune-core",
            version: "0.4.12",
            authors: ["Caleb Etemesi"],
            license: "MIT OR Apache-2.0 OR Zlib",
            source: "registry+https://github.com/rust-lang/crates.io-index",
          },
        },
      ],
    },
  ];

  const htmlNotices = dependencyNotices(sampleLicenses);
  const expectedPreTexts = [...htmlNotices.matchAll(/<pre>([\s\S]*?)<\/pre>/g)]
    .map((m) => decodeHtml(m[1]).replaceAll("\r\n", "\n").trim());
  assert.ok(expectedPreTexts.length >= 2);

  let rustNoticesPath = null;
  let rustVersion = null;
  try {
    const sysroot = execFileSync("rustc", ["--print", "sysroot"], { encoding: "utf8" }).trim();
    const candidate = join(sysroot, "share", "doc", "rust", "COPYRIGHT-library.html");
    if (readFileSync(candidate, "utf8").length > 0) {
      rustNoticesPath = candidate;
      rustVersion = execFileSync("rustc", ["--version"], { encoding: "utf8" }).trim().split(/\s+/)[1] || null;
    }
  } catch {
  }

  const dir = makeTempDir("capy-target-credits-");
  try {
    const { credits: doc } = writeTargetPackagedFiles({
      root,
      outputDir: dir,
      licensing: { licenses: sampleLicenses },
      rustNoticesPath,
      rustVersion,
      fonts: sampleFonts,
    });

    const allCreditTexts = [...doc.fonts, ...doc.open_source]
      .flatMap((entry) => entry.texts.map((id) => doc.texts[id]))
      .join("\n\n");

    const fencedBlocks = [...thirdPartyMarkdown.replaceAll("\r\n", "\n").matchAll(/^```[^\n]*\n([\s\S]*?)^```$/gm)]
      .map((m) => m[1].replace(/\n$/, ""));
    assert.ok(fencedBlocks.length >= 10);
    for (const block of fencedBlocks) {
      assert.ok(allCreditTexts.includes(block), `missing verbatim fenced block: ${block.slice(0, 60)}`);
    }

    const adwaita = doc.fonts.find((entry) => entry.name === "Adwaita Sans");
    const adwaitaText = doc.texts[adwaita.texts[0]];
    assert.ok(adwaitaText.includes("Upstream archive (https://download.gnome.org/sources/adwaita-fonts/50/adwaita-fonts-50.0.tar.xz)"));
    assert.ok(adwaitaText.includes("File · SHA-256"));
    assert.ok(adwaitaText.includes("AdwaitaSans-Regular.ttf · 8381c33b9a44f066f2b99dba3d416a2342891e28c956a35dfd8d16ee2987e6d4"));
    assert.ok(!adwaitaText.includes("```"));
    assert.ok(!adwaitaText.includes("| --- |"));
    assert.ok(!adwaitaText.includes("`8381c33b"));

    const exr = doc.open_source.find((entry) => entry.name === "OpenEXR Rust codec dependencies");
    const exrText = doc.texts[exr.texts[0]];
    assert.ok(exrText.includes("[OpenEXR project](https://www.openexr.com/)"), "fenced markdown stays word for word");
    assert.ok(exrText.includes("The `exrs` Project"), "fenced backticks stay word for word");

    const openNames = doc.open_source.map((entry) => entry.name);
    const sortedNames = [...openNames].sort((a, b) => a.localeCompare(b, "en", { sensitivity: "base" }));
    assert.deepEqual(openNames, sortedNames, "open_source must be sorted as one list");

    for (const pre of expectedPreTexts) {
      assert.ok(allCreditTexts.includes(pre), `missing dependencyNotices text: ${pre.slice(0, 60)}`);
    }

    const example = doc.open_source.find((entry) => entry.name === "example-crate");
    const noAuthor = doc.open_source.find((entry) => entry.name === "no-author-crate");
    assert.equal(example?.author, "Alice Example, Bob Builder");
    assert.equal(noAuthor?.author, "");

    if (rustNoticesPath) {
      const rustHtml = readFileSync(rustNoticesPath, "utf8");
      const rustExpected = parseRustToolchainNotices(rustHtml, rustVersion);
      const rustEntries = doc.open_source.filter((entry) => entry.name === rustExpected.name);
      assert.equal(rustEntries.length, 1);
      assert.equal(rustEntries[0].texts.length, 1);
      const rustText = doc.texts[rustEntries[0].texts[0]];
      assert.equal(rustText, rustExpected.texts[0]);

      const decodePre = (s) => s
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
        .replace(/&#x([0-9a-fA-F]+);/g, (_, hex) => String.fromCodePoint(parseInt(hex, 16)))
        .replaceAll("\r\n", "\n")
        .replaceAll("\r", "\n")
        .trim();

      const allPres = [...rustHtml.matchAll(/<pre>([\s\S]*?)<\/pre>/gi)].map((m) => decodePre(m[1]));
      const uniquePres = new Map();
      for (const raw of allPres) {
        const key = raw.replace(/\s+/g, " ");
        if (!uniquePres.has(key)) uniquePres.set(key, raw);
      }
      assert.ok(allPres.length > uniquePres.size, "COPYRIGHT-library.html contains repeated license texts");
      for (const raw of uniquePres.values()) {
        assert.ok(rustText.includes(raw), `missing unique Rust license text: ${raw.slice(0, 60)}`);
      }
      const dedupLines = rustText.match(/^Same text as .+ under .+\.$/gm) || [];
      assert.equal(dedupLines.length, allPres.length - uniquePres.size, "each repeated license text must become one reference line");
      assert.ok(dedupLines.some((line) => line.startsWith("Same text as LICENSE-")), "reference lines name the original notice file and crate");

      const crates = [...rustHtml.matchAll(/<h3[^>]*>([\s\S]*?)<\/h3>/gi)]
        .map((m) => m[1].replace(/<[^>]+>/g, "").replace(/^📦\s*/, "").trim());
      assert.ok(crates.length > 100);
      for (const crateName of crates) {
        assert.ok(rustText.includes(crateName), `missing Rust crate ${crateName}`);
      }

      const creditsJson = readFileSync(join(dir, CREDITS_FILE_NAME));
      assert.ok(creditsJson.length < 1_000_000, `credits.json must stay under 1 MB, got ${creditsJson.length}`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cleanNoticeMarkdown transforms markdown only outside fenced blocks", () => {
  const input = [
    "See [Site](https://example.test) and `code`.",
    "| A | B |",
    "| --- | --- |",
    "| `x` | [y](https://y.test) |",
    "```text",
    "Keep [raw](https://keep.test) and `ticks` and | table | verbatim.",
    "| --- |",
    "```",
  ].join("\n");
  assert.equal(
    cleanNoticeMarkdown(input),
    [
      "See Site (https://example.test) and code.",
      "A · B",
      "x · y (https://y.test)",
      "Keep [raw](https://keep.test) and `ticks` and | table | verbatim.",
      "| --- |",
    ].join("\n"),
  );
});

test("writeTargetPackagedFiles and writeWindowsNoticePackagedFiles produce valid manifests and enforce notices", () => {
  const dir = makeTempDir("capy-target-");
  try {
    const { credits, manifest, manifestPath } = writeTargetPackagedFiles({
      root,
      outputDir: join(dir, "target"),
      licensing: {
        licenses: [
          {
            id: "MIT",
            name: "MIT License",
            source_path: "LICENSE-MIT",
            text: "MIT License\nCopyright 2026 Test Crate Author\nPermission is hereby granted.",
            used_by: [
              {
                crate: {
                  name: "sample-dep",
                  version: "0.5.0",
                  authors: ["Test Crate Author <test@example.com>"],
                  license: "MIT",
                  source: "registry+https://github.com/rust-lang/crates.io-index",
                },
              },
            ],
          },
        ],
      },
      fonts: sampleFonts,
    });
    assert.equal(manifestPath, join(dir, "target", PACKAGED_MANIFEST_NAME));
    assert.ok(manifest.files[CREDITS_FILE_NAME]);
    assert.equal(manifest.files["fonts/Sample.woff2"].sha256, sha256Hex(sampleFonts.files[0].data));
    assert.ok(credits.fonts.some((entry) => entry.name === "Sample Sans"));
    const modelBytes = readFileSync(join(root, SELECTION_MODEL_REPO_PATH));
    assert.equal(manifest.files[SELECTION_MODEL_FILE_NAME]?.path, SELECTION_MODEL_FILE_NAME);
    assert.equal(manifest.files[SELECTION_MODEL_FILE_NAME]?.size, modelBytes.length);
    assert.equal(manifest.files[SELECTION_MODEL_FILE_NAME]?.sha256, sha256Hex(modelBytes));
    assert.ok(credits.open_source.some((entry) => entry.name === "sample-dep"));

    const noticesDir = join(dir, "Notices");
    mkdirSync(join(noticesDir, "CapyCanvas"), { recursive: true });
    mkdirSync(join(noticesDir, "Cargo", "win-dep-1.0.0"), { recursive: true });
    mkdirSync(join(noticesDir, "NuGet", "Microsoft.Direct3D.DXC.1.8"), { recursive: true });
    mkdirSync(join(noticesDir, "VisualCpp"), { recursive: true });
    mkdirSync(join(noticesDir, "Rust"), { recursive: true });
    writeFileSync(join(noticesDir, "CapyCanvas", "THIRD_PARTY_NOTICES.md"), "## Demo — MIT\n\nDemo body\n");
    writeFileSync(
      join(noticesDir, "Cargo-dependencies.json"),
      JSON.stringify([{ name: "win-dep", version: "1.0.0", license: "MIT", source: "https://crates.io/crates/win-dep/1.0.0" }]),
    );
    writeFileSync(
      join(noticesDir, "Cargo", "win-dep-1.0.0", "Cargo.toml.orig"),
      '[package]\nname = "win-dep"\nauthors = ["Jane Doe <jane@example.com>", "John Smith"]\n',
    );
    writeFileSync(join(noticesDir, "Cargo", "win-dep-1.0.0", "LICENSE-MIT"), "MIT verbatim text for win-dep");
    writeFileSync(join(noticesDir, "NuGet", "Microsoft.Direct3D.DXC.1.8", "LICENSE.txt"), "DXC verbatim license");
    writeFileSync(join(noticesDir, "VisualCpp", "Redist.txt"), "VC++ Redist verbatim");
    writeFileSync(join(noticesDir, "VisualCpp", "ThirdPartyNotices.txt"), "Every notice of Visual Studio");
    writeFileSync(join(noticesDir, "Rust", "COPYRIGHT-library.html"), "<html><title>Copyright notices for Rust</title><body><p>Rust notice body</p></body></html>");

    const win = writeWindowsNoticePackagedFiles({
      noticesDir,
      outputDir: join(dir, "win-packaged"),
      rustVersion: "1.101.0",
      fonts: sampleFonts,
    });
    assert.ok(win.manifest.files["fonts/Sample.woff2"]);
    assert.ok(win.credits.fonts.some((entry) => entry.name === "Sample Sans"));
    const winDep = win.credits.open_source.find((entry) => entry.name === "win-dep");
    assert.equal(winDep?.author, "Jane Doe, John Smith");
    assert.ok(win.credits.texts.includes("MIT verbatim text for win-dep"));
    assert.ok(win.credits.texts.includes("DXC verbatim license"));
    assert.ok(win.credits.texts.includes("VC++ Redist verbatim"));
    assert.ok(!win.credits.texts.some((text) => text.includes("Every notice of Visual Studio")));
    assert.ok(win.credits.texts.some((text) => text.includes("Notices\\VisualCpp\\ThirdPartyNotices.txt")));
    assert.ok(win.credits.open_source.some((entry) => entry.name === "Rust" && entry.version === "1.101.0"));
    assert.ok(win.manifest.files[CREDITS_FILE_NAME]);
    assert.equal(win.manifest.files[SELECTION_MODEL_FILE_NAME]?.size, modelBytes.length);
    assert.equal(win.manifest.files[SELECTION_MODEL_FILE_NAME]?.sha256, sha256Hex(modelBytes));

    rmSync(join(noticesDir, "Cargo", "win-dep-1.0.0", "LICENSE-MIT"));
    assert.throws(
      () => writeWindowsNoticePackagedFiles({ noticesDir, outputDir: join(dir, "win-fail"), fonts: sampleFonts }),
      /has no license notice text/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
