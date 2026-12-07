import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { execFileSync, spawnSync } from "node:child_process";
import { preparePackageOutput } from "../../tools/build/package-files.mjs";

test("store metadata covers the current release and every language in both themes", () => {
  const metadata = JSON.parse(execFileSync("python3", ["-c", `
import json, sys, xml.etree.ElementTree as ET
root = ET.parse(sys.argv[1]).getroot()
lang = "{http://www.w3.org/XML/1998/namespace}lang"
print(json.dumps({"releases": [r.get("version") for r in root.findall("releases/release") if r.find("description") is not None],
    "screenshots": [{"default": s.get("type") == "default", "environment": s.get("environment"), "caption": s.findtext("caption"),
        "images": [{"language": i.get(lang, "en"), "localized": lang in i.attrib, "url": i.text, "width": i.get("width"), "height": i.get("height"), "type": i.get("type")}
            for i in s.findall("image")]} for s in root.findall("screenshots/screenshot")]}))
`, new URL("../layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml", import.meta.url).pathname], { encoding: "utf8" }));
  const version = readFileSync(new URL("../../Cargo.toml", import.meta.url), "utf8").match(/^version = "([^"]+)"$/m)[1];
  const languages = [...readFileSync(new URL("../../crates/layer-ui/src/localization_languages.rs", import.meta.url), "utf8")
    .matchAll(/\("[^"]+", "([^"]+)"/g)].map(match => match[1]);
  assert.ok(metadata.releases.includes(version));
  assert.equal(metadata.screenshots.length, 6);
  assert.equal(metadata.screenshots.filter(s => s.default).length, 1);
  assert.ok(metadata.screenshots[0].default);
  const scenes = new Set();
  for (const screenshot of metadata.screenshots) {
    assert.ok(screenshot.caption);
    const canonical = language => ({ pt_BR: "pt-BR", pt: "pt-BR", zh_CN: "zh-Hans", zh: "zh-Hans", zh_TW: "zh-Hant", zh_HK: "zh-Hant", zh_MO: "zh-Hant" })[language] ?? language;
    assert.deepEqual(screenshot.images.slice(0, languages.length).map(image => canonical(image.language)), languages);
    assert.deepEqual(screenshot.images.slice(languages.length).map(image => image.language), ["pt", "zh", "zh_HK", "zh_MO"]);
    assert.match(screenshot.environment, /^gnome(?::dark)?$/);
    const theme = screenshot.environment === "gnome:dark" ? "dark" : "light";
    const scene = screenshot.images[0].url.match(/\/(paint|sketch|photo)-(light|dark)\.png$/)[1];
    scenes.add(`${scene}-${theme}`);
    for (const image of screenshot.images) {
      if (!["pt", "zh", "zh_HK", "zh_MO"].includes(image.language))
        assert.equal(image.language, ({ "pt-BR": "pt_BR", "zh-Hans": "zh_CN", "zh-Hant": "zh_TW" })[canonical(image.language)] ?? image.language);
      assert.equal(image.localized, image.language !== "en");
      assert.equal(image.url, `https://capycanvas.art/store/gtk/${canonical(image.language).toLowerCase()}/${scene}-${theme}.png`);
      assert.deepEqual([image.type, image.width, image.height], ["source", "2486", "1686"]);
    }
  }
  assert.equal(scenes.size, 6);
  assert.equal(new Set(metadata.screenshots.flatMap(s => s.images.map(image => image.url))).size, 90);
  assert.match(metadata.screenshots[0].images[0].url, /\/en\/paint-light\.png$/);
});

test("desktop locale filtering selects localized store images and preserves English fallback", t => {
  const result = spawnSync("/usr/bin/python3", ["-c", `
import json, pathlib, sys
try:
    import gi
    gi.require_version("Xmlb", "2.0")
except (ImportError, ValueError):
    sys.exit(77)
from gi.repository import Xmlb, GLib
xml = pathlib.Path(sys.argv[1]).read_text()
for locale, language in [("en_US", "en"), ("ja_JP", "ja"), ("zh_CN", "zh-hans"), ("zh_TW", "zh-hant"), ("zh_HK", "zh-hant"), ("zh_MO", "zh-hant"), ("zh_SG", "zh-hans"), ("ko_KR", "ko"),
        ("es_ES", "es"), ("pt_BR", "pt-br"), ("pt_PT", "pt-br"), ("id_ID", "id"), ("fr_FR", "fr"), ("de_DE", "de"), ("ru_RU", "ru"),
        ("th_TH", "th"), ("vi_VN", "vi"), ("tr_TR", "tr"), ("it_IT", "it"), ("zz_ZZ", "en")]:
    builder = Xmlb.Builder()
    for variant in GLib.get_locale_variants(locale + ".UTF-8"):
        builder.add_locale(variant)
    builder.add_locale("C")
    source = Xmlb.BuilderSource()
    source.load_xml(xml, 0)
    builder.import_source(source)
    silo = builder.compile(Xmlb.BuilderCompileFlags.SINGLE_LANG)
    images = silo.query("component/screenshots/screenshot/image", 0)
    assert len(images) == 6, (locale, len(images))
    assert all("/" + language + "/" in image.get_text() for image in images), locale
`, new URL("../layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml", import.meta.url).pathname], { encoding: "utf8" });
  if (result.status === 77) return t.skip("XMLB introspection is not installed");
  assert.equal(result.status, 0, result.stderr || result.error?.message);
});

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "capy-native-package-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

test("Arch setup installs the recipe dependency graph in a coherent system upgrade", t => {
  const root = fixture(t), log = join(root, "pacman.json");
  writeFileSync(join(root, "sudo"), '#!/bin/sh\nexec "$@"\n', { mode: 0o755 });
  writeFileSync(join(root, "pacman"), `#!${process.execPath}\nrequire("node:fs").writeFileSync(${JSON.stringify(log)}, JSON.stringify(process.argv.slice(2)));\n`, { mode: 0o755 });
  execFileSync("bash", [new URL("../../tools/build/arch-setup.sh", import.meta.url).pathname, "--print"], {
    env: { ...process.env, PATH: `${root}:/usr/bin:/bin` },
  });
  const args = JSON.parse(readFileSync(log));
  assert.deepEqual(args.slice(0, 2), ["-Syu", "--needed"]);
  const metadata = readFileSync(new URL("../../packaging/arch/capycanvas-git/.SRCINFO", import.meta.url), "utf8");
  for (const [, dependency] of metadata.matchAll(/^\s*(?:make)?depends = (.+)$/gm))
    assert.ok(args.includes(dependency), `Missing Arch dependency: ${dependency}`);
  assert.ok(args.includes("base-devel"));
  assert.equal(args.at(-1), "--print");
});

test("the generated application icon has one viewport and preserves the shared capybara", t => {
  const root = fixture(t), build = join(root, "build-icon");
  execFileSync("rustc", ["--edition=2024", new URL("./build.rs", import.meta.url).pathname, "-o", build]);
  execFileSync(build, [], {
    cwd: new URL(".", import.meta.url), env: { ...process.env, OUT_DIR: root },
  });
  execFileSync("python3", ["-c", `
import sys, xml.etree.ElementTree as ET
icon, mark = [ET.parse(path).getroot() for path in sys.argv[1:]]
ns = "{http://www.w3.org/2000/svg}"
assert icon.tag == ns + "svg" and not icon.findall(".//" + ns + "svg"), "Launcher icons need a single SVG viewport"
assert icon.get("width") == icon.get("height") == "512"
assert icon.find(ns + "rect").get("fill") == "#767676"
group = icon.find(ns + "g")
assert group.get("color") == "#f6f5f4"
assert [path.attrib for path in group.iter(ns + "path")] == [path.attrib for path in mark.iter(ns + "path")]
assert list(group.iter(ns + "path")), "The app icon must contain the capybara"
`, join(root, "art.capycanvas.CapyCanvas.svg"), new URL("../../assets/icons/layer-zen-looking-up-symbolic.svg", import.meta.url).pathname]);
});

test("staging only clears an owned generated directory", t => {
  const root = fixture(t), output = join(root, "package");
  mkdirSync(output);
  writeFileSync(join(output, "keep"), "unrelated content");
  assert.throws(() => preparePackageOutput(output), /unmarked/);
  assert.equal(readFileSync(join(output, "keep"), "utf8"), "unrelated content");
  writeFileSync(join(output, ".capy-package"), "Generated Capy Canvas native package\n");
  preparePackageOutput(output);
  assert.ok(!existsSync(join(output, "keep")));
  assert.ok(existsSync(join(output, ".capy-package")));
});

test("staging refuses a package symlink and preserves its target", t => {
  const root = fixture(t), target = join(root, "target"), output = join(root, "package");
  preparePackageOutput(target);
  writeFileSync(join(target, "keep"), "content");
  symlinkSync(target, output);
  assert.throws(() => preparePackageOutput(output), /unmarked/);
  assert.equal(readFileSync(join(target, "keep"), "utf8"), "content");
});

function packageFixture(t) {
  const root = fixture(t);
  for (const path of ["apps/layer-linux/package.mjs", "tools/build/package-files.mjs",
    "apps/layer-linux/gtk-runtime.mjs", "tools/build/dependency-notices.mjs", "tools/build/gtk-runtime/build.sh",
    "tools/build/gtk-runtime/check-env.py"]) {
    mkdirSync(join(root, path, ".."), { recursive: true });
    cpSync(new URL(`../../${path}`, import.meta.url), join(root, path));
  }
  preparePackageOutput(join(root, "dist/capycanvas-linux"));
  writeFileSync(join(root, "dist/capycanvas-linux/keep"), "existing package");
  return root;
}

test("runtime staging relocates every private library in the checksum manifest", t => {
  const root = fixture(t), build = join(root, "build"), prefix = join(build, "prefix"), output = join(root, "output"), bin = join(root, "bin");
  mkdirSync(join(prefix, "lib"), { recursive: true });
  mkdirSync(join(prefix, "share/doc/capycanvas-gtk"), { recursive: true });
  mkdirSync(bin);
  writeFileSync(join(bin, "bash"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  const files = {};
  const names = ["libgtk-4.so.1", ...["glib", "gobject", "gio", "gmodule", "gthread"].map(name => `lib${name}-2.0.so.0`)];
  names.push(...["pango", "pangocairo", "pangoft2"].map(name => `lib${name}-1.0.so.0`));
  for (const name of names) {
    writeFileSync(join(prefix, "lib", name), name);
    files[`lib/${name}`] = createHash("sha256").update(name).digest("hex");
  }
  writeFileSync(join(prefix, "manifest.json"), JSON.stringify({ files }));
  const script = `import { stageGtkRuntime } from ${JSON.stringify(new URL("./gtk-runtime.mjs", import.meta.url).href)};
    console.log(JSON.stringify(stageGtkRuntime(${JSON.stringify(root)}, ${JSON.stringify(output)})));`;
  const result = spawnSync(process.execPath, ["--input-type=module", "-e", script], {
    encoding: "utf8", env: { ...process.env, PATH: bin, CAPY_GTK_BUILD_DIR: build },
  });
  assert.equal(result.status, 0, result.stderr);
  const staged = JSON.parse(result.stdout);
  assert.deepEqual(Object.keys(staged.files).sort(), names.map(name => `lib/capycanvas/gtk/${name}`).sort());
  for (const name of names) assert.equal(readFileSync(join(output, "lib/capycanvas/gtk", name), "utf8"), name);
});

test("preparing original license notices preserves the existing package without compiling", t => {
  const root = packageFixture(t), bin = join(root, "bin");
  mkdirSync(bin);
  for (const [name, body] of [
    ["rustc", 'printf "host: x86_64-unknown-linux-gnu\\n"'],
    ["cargo-about", `printf '%s' '${JSON.stringify({ licenses: [{ name: "MIT", source_path: "LICENSE",
      text: "Copyright 2026 Fixture author", used_by: [{ crate: { name: "fixture", version: "1.0", source: "registry" } }] }] })}'`],
    ["cargo", "exit 99"], ["bash", "exit 99"],
  ]) writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  const result = spawnSync(process.execPath, [join(root, "apps/layer-linux/package.mjs"), "--prepare"],
    { encoding: "utf8", env: { ...process.env, PATH: bin, LAYER_CARGO_ABOUT: join(bin, "cargo-about") } });
  assert.equal(result.status, 0, result.stderr);
  assert.match(readFileSync(join(root, "target/linux-package-licenses.html"), "utf8"), /Copyright 2026 Fixture author/);
  assert.equal(readFileSync(join(root, "dist/capycanvas-linux/keep"), "utf8"), "existing package");
});

test("offline packaging requires prepared notices before replacing an existing package", t => {
  const root = packageFixture(t);
  const result = spawnSync(process.execPath, [join(root, "apps/layer-linux/package.mjs"), "--offline"],
    { encoding: "utf8", env: { ...process.env, PATH: "", LAYER_CARGO_ABOUT: "/missing/cargo-about" } });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /ENOENT.*linux-package-licenses\.html/);
  assert.equal(readFileSync(join(root, "dist/capycanvas-linux/keep"), "utf8"), "existing package");
});

test("offline packaging refuses missing GTK sources without downloading", t => {
  const root = packageFixture(t), bin = join(root, "bin"), downloaded = join(root, "downloaded");
  mkdirSync(bin);
  mkdirSync(join(root, "target"));
  writeFileSync(join(root, "target/linux-package-licenses.html"), "prepared notices");
  writeFileSync(join(bin, "curl"), `#!/bin/sh\nprintf attempted > '${downloaded}'\nexit 99\n`, { mode: 0o755 });
  const result = spawnSync(process.execPath, [join(root, "apps/layer-linux/package.mjs"), "--offline"], {
    encoding: "utf8", env: { ...process.env, PATH: `${bin}:/usr/bin`, CARGO_NET_OFFLINE: "false", CAPY_GTK_BUILD_DIR: join(root, "gtk") },
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /GTK source archive is missing from the offline cache/);
  assert.ok(!existsSync(downloaded));
});
