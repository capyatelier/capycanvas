# Supplemental binary notices

Cargo omits the root license texts from these published crate archives. The
package collector fails for any unreviewed omission. These version-specific
entries supplement the exact locally resolved Windows dependency tree.

- spirv 0.4.0+sdk-1.4.341.0: Apache-2.0, from
  [rspirv at its crate source commit](https://github.com/gfx-rs/rspirv/blob/8afc3d0ac8e158128cd1410bb2e4b4c26ab11bb4/LICENSE).
- profiling and profiling-procmacros 1.0.18: the included MIT option is copied verbatim from
  [its crate source commit](https://github.com/aclysma/profiling/blob/8271551172eb6fa4cba47369aedd93790c623df9/LICENSE-MIT).
  SHA-256: c8167fdeeed46d3f244d3f85c5bf998ce889343691c32be2c61a8bc4b5c08333.
- accesskit 0.25.2, accesskit_consumer 0.39.2 and accesskit_windows 0.35.2: the MIT option and
  the BSD notice of their Chromium-derived files, copied verbatim from
  [the crates' source commit](https://github.com/AccessKit/accesskit/tree/f3026222559c7f5f46d8f25cb7404de68eb149f0).
  SHA-256: 23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3 (LICENSE-MIT),
  845022e0c1db1abb41a6ba4cd3c4b674ec290f3359d9d3c78ae558d4c0ed9308 (LICENSE.chromium).

- i_overlay 9.5.0: the MIT option at
  [its crate source commit](https://github.com/iShape-Rust/iOverlay/blob/84c5fb14931eebbdcf52175daa81b206fadbdfce/LICENSE-MIT).
  SHA-256: 260cc580f53a756821a0f35475e2cd6da790f8fed0efc058252fe1bed8f2689e.
- i_key_sort 0.12.0: the MIT notice at
  [its crate source commit](https://github.com/iShape-Rust/iKeySort/blob/688424e09b7758d04e62e350160d164c7384f54b/LICENSE).
  SHA-256: 47e00f18b265d350a2860d3899f17dd1c7689b966545e929df8ffa7033f5acdc.
- wuff 0.2.10: the MIT notice at
  [its crate source commit](https://github.com/nicoburns/wuff/blob/0bb77cb3448100b8f560abf796014c8b85d75e23/LICENSE).
  SHA-256: 4b373ba4395e35d44ba1f41202c179b57ca3c5ba5e4a1aaafa1547aede7e1eb7.

The Apache entry uses the repository's unmodified Apache-2.0 license text.
The collector also includes Rust's installed standard-library copyright report,
NuGet license/notice files, the Visual C++ redistribution list, and the project's
source, asset and branding terms. Generated dependency inventories remain local.

The portable photo dependencies also require:

- atomig-macro 0.4.0: the original MIT notice at
  [the recorded source revision](https://github.com/LukasKalbertodt/atomig/blob/abd42e50a6a1b0615505189a780fcb5da19d7385/LICENSE-MIT).
  SHA-256: 6f54826bbf67526f2d41937c1904ae2de63ef5707b80c68deadbf073b5669c40.
- simd_helpers 0.1.0: the original MIT notice at the license-only follow-up
  [revision pinned in the shared build configuration](https://github.com/lu-zero/simd_helpers/blob/82040194cd05affb060bf94d6f19f82a771d07fb/LICENSE).
  SHA-256: d69f24ad84ec2ade64c0b68bdb31b41170e997b158370342056918329cc9af1e.
- zune-core 0.4.12, zune-inflate 0.2.54 and zune-jpeg 0.4.21: the checked-in Zlib notice from
  tools/build/licenses, using the same SHA-256 as tools/build/about.toml.
  Checksums refer to original LF text; Windows checkout CRLF is normalized.

Vendored crates use their actual source notices and manifests; registry copies
are not substituted for patched sources. THIRD_PARTY_NOTICES.md retains the
portable photo dependencies' full notices and AV1 patent statement.

The Fluent dependency graph also requires these complete original MIT notices
from tools/build/licenses, pinned by the collector and tools/build/about.toml:

- fluent-langneg 0.13.1: [LICENSE-MIT at its recorded source revision](https://github.com/projectfluent/fluent-langneg-rs/blob/7fdc590466ea63ca2367ac10fb1b881fe561f1a8/LICENSE-MIT).
  SHA-256: 016fcc02048817d628b04b140c54db290fd9d29a5e8a55b77871194e810716ac.
- intl_pluralrules 7.0.2: [intl_pluralrules/LICENSE-MIT at its recorded source revision](https://github.com/zbraniecki/pluralrules/blob/d0715d5b7cca72e228d6e6c4de154bd30dfdd06a/intl_pluralrules/LICENSE-MIT).
  SHA-256: 23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3.

The published type-map 0.5.1 archive already supplies its complete LICENSE-MIT
and LICENSE-APACHE; the collector retains both, including the original authors.
