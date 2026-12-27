# Releasing

[Developer guide](README.md)

Use this guide to release Linux, Web, Android, Windows, macOS and iPadOS from
one tested source tag. Run commands from the repository root. Platform guides
provide test and build details; the release sequence lives here.

## Distribution channels

| Platform | Configured distribution path | What to verify |
| --- | --- | --- |
| Linux x86_64 | Signed Flatpak download and project-hosted update repository | Publish the GitHub Release, deploy Flatpak updates, verify installation and updating. Flathub app publication is not configured by these workflows. |
| Web | Downloadable static/PWA ZIP and `editor.capycanvas.art` | Publish the ZIP and deploy the editor from the same tag; verify the live revision and offline/update journeys. |
| Android ARM64 and x86-64 | Direct Play-signed APK; Play internal, closed (`alpha`) and open (`beta`) testing, and production | Verify both installation paths and check the tracks' current review state before promotion. |
| Windows x64 and ARM64 | Signed installer and portable ZIP, plus MSIX for Partner Center | Verify both downloads and the MSIX contents on each architecture before uploading the MSIX. Store certification and publication are separate from CI. |
| macOS Apple silicon | Signed, notarized DMG and Mac App Store archive upload | Verify download, Gatekeeper, installation and updating; check Store processing, review and release separately. |
| iPadOS | App Store Connect archive upload and TestFlight | Verify processing and availability of the exact build to the intended tester group. Beta review and production App Store submission are separate actions. |

Check current account and review states before each release. A public beta link,
successful upload or previous release does not prove that this build is available
to testers. Store setup and production launch are separate tasks; complete the
configured channels and report deferred channels explicitly.

## Publishing a release

### 1. Check access and readiness

Use the assigned worktree and install the [Git hooks](../COMMIT_GUIDE.md).
Confirm authorized Actions access to `capyatelier/capycanvas`,
`capyatelier/capycanvas-release` and `capyatelier/capycanvas-web`, approval access
to the protected `release` environment, and the configured
[signing credentials](#signing-credentials). Confirm Play upload/internal testing
access and App Store Connect upload/TestFlight access. Check existing reviews
before changing either testing channel.

**Pushing a release tag has store side effects.** It signs packages, uploads to
Play, rolls out internal testing, and uploads both iPad and Mac Store builds to
App Store Connect. Validation and every platform package must succeed before
Play or Apple uploads start. CI creates the draft GitHub Release once every
package succeeds; a failed Play or Apple upload fails its own job and shows in
the run summary without holding back the draft. Finish that store channel
separately; Partner Center upload is separate from CI. There is no
platform-skip input. Restore missing required access before tagging; an unsigned
build is not a substitute for signed distribution.

Run the [checks for the changes](testing.md), the
[publication checks](publication.md#separate-binary-release-gate) and affected
[performance measurements](../PERFORMANCE_TARGETS.md) on reference hardware.
Arrange private test profiles and [reserved devices](devices.md) for final
package verification on every host. Keep sanitized evidence under
`artifacts/release/<tag>/`; record the tag, commit, workflow runs, package hashes,
journeys, failures and each channel's actual state.

### 2. Prepare one version and source commit

`main` already carries the next minor version under the [version rules](#versions);
a patch sets its own on the [release branch](#release-branches-and-patch-releases).
After editing the workspace version in `Cargo.toml`, regenerate derived files:

```bash
cargo update --workspace --offline
```

Add the matching `<release>` with notes in words a painter knows to
`apps/layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml`. The workflow shares
these notes with Google Play, which allows
[500 Unicode characters per language](https://support.google.com/googleplay/android-developer/answer/9859348).
Keep any compatibility warning within that limit; validation runs before platform
jobs and before a direct Play upload. Generate and review the
[saved-data fixtures](#saved-data-fixtures) at this version before committing,
unless it's a patch release that leaves saved-data code alone.
Commit these files together. Fetch and
rebase onto `origin/main`, rerun checks, and land the tested
commit on `origin/main` under the [commit guide](../COMMIT_GUIDE.md).
Set these variables to that version and commit, not a later moving `main`:

```bash
CAPY_RELEASE_VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
CAPY_RELEASE_TAG="v$CAPY_RELEASE_VERSION"
CAPY_RELEASE_COMMIT=$(git rev-parse HEAD)
gh workflow run ci.yml --repo capyatelier/capycanvas --ref main
gh run list --repo capyatelier/capycanvas --workflow ci.yml \
  --commit "$CAPY_RELEASE_COMMIT" --json databaseId,status,conclusion,url
```

CI results don't gate the release. When the release changes saved-data code,
run the Compatibility workflow on the release commit before tagging, or
`python3 tools/compat/run.py all` locally on that commit, with `releases=all` and
`modes=all`; verify the workflow's `headSha`, require every compatibility job to
pass and inspect its report artifacts. Run a release dry run on the release commit
when anything that builds or packages the apps changed since the last release
(release scripts, asset generators, project settings, `release.yml`); 1.1.1's tag
failed on an iPad-only path of a new icon generator that no other check ran.
Otherwise it's optional: the tag run builds and checks the same packages, and a
tag whose build fails for a code reason is left behind for the next patch number.
To dry-run:

```bash
gh workflow run release.yml --repo capyatelier/capycanvas --ref main
gh run list --repo capyatelier/capycanvas --workflow release.yml \
  --event workflow_dispatch --json databaseId,headSha,status,conclusion,url
```

Select a branch or existing tag containing the candidate. Confirm the run's
`headSha` equals `CAPY_RELEASE_COMMIT`, since `main` can advance before dispatch.
Every job checks out that run's immutable source revision. Manual runs default
to `publish=false` and produce unsigned packages, including when an existing
tag is selected; they do not import release signing credentials, upload to
stores, deploy or create a GitHub Release, and no release-environment approval
is needed. Passing `-f publish=true` on a version tag signs and publishes the
selected `platforms` behind the `release` environment approval click without
creating a GitHub Release; passing `-f publish=true` on a branch still runs as
an unsigned dry run. Only a signed non-beta tag requires the version's AppStream
release notes; dry runs check them when they exist.
Use a revision containing this workflow: older tags execute their historical
workflow.

For Windows package checks, use `gh workflow run release.yml -f windows-packages-only=true -f source_ref=<full-commit-sha>`.
That mode builds the existing x64 and ARM64 portable ZIP, installer and MSIX
packages. It records the selected source revision separately from the workflow
revision. Run the Windows release checks and native journeys separately; the
package-only summary requires the version and Windows package jobs to pass.

Require the **Release dry run** to succeed and inspect its job summary. Download
`release-report` for the commit, job outcomes and `SHA256SUMS`; package artifacts
end in `-package`, and `ipad-archive` contains the unsigned device archive. Test
reports have separate artifact names and remain available after test failures.
Download packages into one fresh directory to check the checksum manifest.
Complete the hardware journeys below before treating the candidate as qualified;
software adapters do not establish hardware rendering or performance.

### 3. Tag and collect the signed candidate

```bash
git tag -a "$CAPY_RELEASE_TAG" "$CAPY_RELEASE_COMMIT" -m "Capy Canvas $CAPY_RELEASE_VERSION"
git push origin "$CAPY_RELEASE_TAG"
gh run list --repo capyatelier/capycanvas --workflow release.yml \
  --branch "$CAPY_RELEASE_TAG" --json databaseId,headSha,status,conclusion,url
```

After tagging a release from `main`, set `main` to the next minor version
(1.2.0 after 1.1.0) and regenerate the derived files in one commit, without an
AppStream entry.

Approve the protected environment when required. Follow the run for this tag and
commit until all jobs finish. Use `gh run view <run-id> --repo
capyatelier/capycanvas` to inspect results. If a job fails, follow
[recovery](#recovering-a-failed-release) before retrying uploads.

CI creates a draft with the [package outputs](#release-workflow), `SHA256SUMS`
and provenance attestations. Expect fourteen assets: the thirteen output files in the
table, including the Flatpak reference and repository archive, plus `SHA256SUMS`.
The iPad and Mac Store builds are uploaded to App Store Connect; their archives
are retained privately and are not attached to the release.
The macOS DMG uses HFS+ with capacity calculated from logical payload sizes and
filesystem headroom; allocated source blocks and automatic image-size estimates
can undercount resources. Image creation and verification must both succeed
before signing, notarization and Gatekeeper assessment.
Use the authenticated CLI with the explicit tag to find the draft; the latest
published release is still the previous version. A draft can return 404 from
the REST release-by-tag endpoint even when the CLI can find it.
Download to a fresh directory, check the thirteen checksum subjects, and verify
provenance for every asset, including the checksum manifest:

```bash
CAPY_RELEASE_DOWNLOADS="artifacts/release/$CAPY_RELEASE_TAG/downloads"
gh release view "$CAPY_RELEASE_TAG" --repo capyatelier/capycanvas \
  --json isDraft,tagName,targetCommitish,assets
gh release download "$CAPY_RELEASE_TAG" --repo capyatelier/capycanvas \
  --dir "$CAPY_RELEASE_DOWNLOADS"
(cd "$CAPY_RELEASE_DOWNLOADS" && sha256sum --check SHA256SUMS) || exit 1
for CAPY_RELEASE_ASSET in "$CAPY_RELEASE_DOWNLOADS"/*; do
  gh attestation verify "$CAPY_RELEASE_ASSET" --repo capyatelier/capycanvas \
    --source-ref "refs/tags/$CAPY_RELEASE_TAG" \
    --source-digest "$CAPY_RELEASE_COMMIT" \
    --signer-workflow capyatelier/capycanvas/.github/workflows/release.yml \
    --deny-self-hosted-runners || exit 1
done
```

### 4. Verify the exact packages and beta build

This step checks that packaging, installation and the installed environment broke
nothing. That covers what development builds never exercise: installers, signing
and entitlements, sandbox permissions, file associations, install locations and
default configuration. App behaviour is covered before the release by the test
suites and isn't retested here. On each
supported host, install the final signed package from the tag build the way a
user would, including updating from the previous release, then launch the
installed app and do a few basic operations: draw a few strokes, pan, zoom and
rotate the canvas, and open a panel and a menu. Where it's set up, also check
that the previous release's saved workspaces and settings still load after the
update; this check is useful but not required. Use private profiles and test
identities under [testing](testing.md) and [devices](devices.md); never replace a
user's installation or use their drawings. Record any limitation in verifying
the production identity rather than treating a rebuilt test package as the
exact download.

Report package checks and installation/runtime journeys separately. Signatures,
static inspection, source builds and private-identity installer tests do not
verify the production package's installation or runtime. Software GPU results
do not qualify painting or performance on hardware. Record unavailable hardware,
portals or store access as unverified, with the attempted check and its result.
If the user explicitly defers a device journey, continue the authorized uploads
and report that journey as unverified; the exception applies only to that check.

Verify Android's downloaded APK without Google services and Play internal
installation separately ([Android checks](#android-apk)). On macOS check the
downloaded DMG's signature and Gatekeeper acceptance; on Windows check signatures
of the executables inside the ZIP and of the installer, plus installation/update
journeys under [Windows packaging](windows.md#package), and run
`tools/windows-vm/windows-vm.py fixtures smoke ctk-saved-data` on the release commit. Test the Web ZIP's offline
and update journeys under [Web packaging](web-packaging.md#preview-and-test). Verify the
TestFlight build number derived from this version on a reserved iPad.

For an intentional pre-release format change, follow [AGENTS.md](../../AGENTS.md):
include the limitation in release and beta notes, preserve original fixture
files, and tell testers to export flattened PNGs before updating. Report old-file
editing/recovery separately from current-format save/reopen. A failed package
check needs diagnosis: distinguish an application or package defect from an
unavailable test environment or obsolete fixture. Preserve failing results;
passing an isolated retry does not erase a failure in the full journey. A
confirmed application or package defect needs a fix and new version before
publication.

### 5. Complete the configured store channels

Check Play Console for the exact internal version and any closed-track review.
If that version is already in review, record the pending state and leave the
review running. If a newer version needs promotion and no review is pending, use
the
[Android promotion procedure](#android-apk). An internal-only release can finish
with closed testing reported as awaiting review or setup; never cancel a review
to force the release through.

Complete the [store procedures](#store-submission-is-separate-from-upload)
for the intended tester group and any authorized production submissions. Report
processing, review and release state separately for each store. A successful
upload does not establish production availability.

### 6. Publish and deploy all public surfaces

Publish the tested draft through GitHub Releases or:

```bash
gh release edit "$CAPY_RELEASE_TAG" --repo capyatelier/capycanvas --draft=false
```

With immutable releases enabled, assets and tag cannot change afterward. Keep
this a stable GitHub Release: Flatpak updates deploy only from the latest
published release that is neither a draft nor a prerelease, even while mobile
distribution remains in beta.

Publishing deploys nothing by itself. Run each repository's release workflow:
`published.yml` updates the [Flatpak repository](#linux-flatpak), and `site.yml`
and `deploy.yml` deploy the [website and online editor](#website-and-online-editor).

```bash
gh workflow run published.yml --repo capyatelier/capycanvas -f tag="$CAPY_RELEASE_TAG"
gh workflow run site.yml --repo capyatelier/capycanvas-web --ref main
gh workflow run deploy.yml --repo capyatelier/capycanvas-release -f ref="$CAPY_RELEASE_TAG"
```

Wait for all three, verify the public reference and repository signatures, and
test installation and updates from the preceding Flatpak release in an isolated
environment ([Linux Flatpak](#linux-flatpak)).

### 7. Report completion by channel

Verify live downloads and release notes, the editor's source commit, the Flatpak
update source, Play internal installation and TestFlight tester availability.
Report the version/tag and evidence, each delivered channel, pending reviews,
deferred stores, failures and unverified journeys. Distinguish successful delivery
from verified use of each package. Required checks or deployments still failing
make the release incomplete; explicitly deferred device checks, pending Store
uploads, and Play, TestFlight or production submissions awaiting review must stay
visible in the report.

## Store submission is separate from upload

For iPad and Mac, wait for App Store Connect processing, select the exact
version/build in TestFlight, complete test information and export-compliance
questions, and
add it to the intended external group. Follow Apple's
[external-testing steps](https://developer.apple.com/help/app-store-connect/test-a-beta-version/invite-external-testers/)
to submit for beta review or start testing when eligible. Verify the beta review
state and tester availability separately. An uploaded build or membership in an
internal group does not confirm external distribution. TestFlight beta review
and production App Store submission are separate actions.

With authorized API-key access, the same steps can use App Store Connect's API:
set the shared notes as
[`betaBuildLocalizations.whatsNew`](https://developer.apple.com/documentation/appstoreconnectapi/post-v1-betabuildlocalizations),
submit a
[`betaAppReviewSubmission`](https://developer.apple.com/documentation/appstoreconnectapi/post-v1-betaappreviewsubmissions),
and [attach the existing beta group](https://developer.apple.com/documentation/appstoreconnectapi/post-v1-builds-_id_-relationships-betagroups).
Read the exact build with `buildBetaDetail` and `betaGroups` included to verify
its state and group membership. `WAITING_FOR_BETA_REVIEW` means review is pending;
`IN_BETA_TESTING` means beta distribution is enabled. Preserve existing groups
and testers.

For production on either Apple platform, select the processed build in its App
Store version, complete the current listing and compliance requirements, and
submit for App Review when authorized. Verify approval and release state
separately from TestFlight availability.

For Windows, CI produces both architectures' MSIX packages but does not upload
or submit them to Microsoft Store. When authorized, upload the exact packages
through Partner Center or its supported submission API, complete the current
submission requirements, and submit for certification. Verify package validation,
certification and publication separately. Azure signing access alone does not
establish Partner Center access. The unsigned MSIX is for the Store to sign;
the signed installer is a separate delivery channel.

## Website and online editor

Cloudflare serves the site, release downloads, the editor and the Flatpak
repository. [Step 6](#6-publish-and-deploy-all-public-surfaces) runs the **Site** workflow (`site.yml`) in
`capyatelier/capycanvas-web`, which copies the release to
`downloads.capycanvas.art` and redeploys the marketing site, and the editor's
`deploy.yml` in `capyatelier/capycanvas-release` for the tag, which builds the
editor from that tag and deploys it. Rerun either command to repeat that
deployment.

Wait for the site's checks and deployment and for the editor's `deploy.yml`.
Verify the public
[downloads](https://capycanvas.art/download/) and
[release notes](https://capycanvas.art/download/past-versions/), including any
compatibility warning. Verify [the editor](https://editor.capycanvas.art/)
against `release/source.json` and `release/manifest.json` in the
`capyatelier/capycanvas-release` Git repository; these are not public editor URL
paths. Their `commit` and `source.commit`, respectively, must match
`CAPY_RELEASE_COMMIT`. Compare the live `index.html`, `sw.js`, application JS and
Wasm sizes and SHA-256 hashes with that manifest. The editor rebuilds the source
and prepares it for its domain, so its bytes can differ from the downloadable
Web ZIP. Check the live content before reporting the update complete.

The deployment does not run browser checks. Open the public editor in Chromium
with a hardware GPU and a fresh profile, check that it starts, draws and reopens
offline, and record the result. A release asset alone does not update either
site.

If the editor's source commit is already built, `deploy.yml` makes no new
commit and redeploys the committed package, so rerunning it retries a failed
delivery. Recheck the public content afterwards.

## Release branches and patch releases

Fixes for a published or tagged release go on a release branch, so the commits
other people keep landing on `main` don't enter a patch release.

- **Create the branch from the release tag** the first time the release needs a
  fix, named after its major and minor version:
  `git push origin "v1.1.0^{commit}:refs/heads/v1.1"`.
- **Every fix lands on `main` too.** Land it on `main` with its regression test,
  then cherry-pick it onto the release branch. A fix that only makes sense on the
  branch says why in its commit message.
- **Cut the patch on the branch.** Follow [step 2](#2-prepare-one-version-and-source-commit)
  on the release branch head: set `Cargo.toml` to the patch version (1.1.1),
  add its AppStream release entry, and generate its
  [saved-data fixtures](#saved-data-fixtures) if it changes saved-data code.
  Then tag that commit (`v1.1.1`) and
  continue from [step 3](#3-tag-and-collect-the-signed-candidate).
- **The release workflow accepts the tag** when its commit is on `main` or on the
  release branch for its major and minor version. A branch created from a tag
  older than this rule needs the workflow change cherry-picked first.
- **Bring the record back to `main`.** After publishing, copy the patch's
  AppStream release entry and any saved-data fixture directories to `main`, but
  not its `Cargo.toml` version, so later releases list the patch and keep reading
  its saved data.

GitHub rulesets keep `main` and release branches (`v<major>.<minor>`) from being
deleted or force-pushed, and keep release tags (`v<major>.<minor>.<patch>`) from
being moved or deleted. The `release` environment deploys only from `v*` tags.

## Recovering a failed release

If an application check requires a code fix, discard the unpublished draft and
release the next patch version from the [release branch](#release-branches-and-patch-releases).
Never move a tag or reuse a version. A delivery or store-setup failure can be retried with the preserved,
unchanged build. Download retained artifacts with `gh run download <run-id>
--repo capyatelier/capycanvas --dir artifacts/release/<tag>/recovered` and follow
the [Android recovery steps](#android-apk). Inspect completed store uploads before
rerunning any job: rerunning a successful `apple-publish` matrix job repeats the same
version/build upload, and the workflow has no duplicate-upload recovery for it.
Rerun only failed jobs when safe, rather than the whole release workflow.

For a published release, repeat delivery with the unchanged assets: use
`gh workflow run published.yml --repo capyatelier/capycanvas -f tag=<tag>` for the
latest stable release, or repeat the
[website/editor deployment](#website-and-online-editor).
These retries do not require a new application version. Recheck live results and
record any channel still blocked; never replace immutable assets or move the tag.

## Access and public documentation

The [security policy](../../SECURITY.md) covers private vulnerability reporting
and repository protections. Security automation opens findings and update pull
requests; publication still follows the testing and signing steps in this guide.

Read current workflows before releasing. Obtain missing access privately from
the maintainer; never request credentials in an issue or commit.

Keep workflow names, commands, public download URLs, credential variable names
and public verification keys here. Keep credential values, account identifiers,
tester identities, internal invitation links, local credential paths and signing
backups out of the repository, issues and release notes. Review staged changes
before committing. Ignored `artifacts/` and `*.local.md` can hold local test
evidence and handoff notes, but are not secure storage for credentials; sanitize
their contents before sharing them. Use an approved authentication session or
short-lived process environment for API access. Keep tokens out of command
arguments, shell traces and saved request/response logs. A new agent obtains
current private access and tester details from the maintainer, not from
repository history.

## Saved-data fixtures

Before tagging, run the ignored `write_compat_fixtures` tests with the release
version already set, `CAPY_RELEASE_VERSION` exported as that version, and
`CAPY_COMPAT_OUT` naming each crate's new
`tests/compat/<release>/` directory. Use the release commit's own writers,
including the real SQLite and Web store encoders:

```bash
export CAPY_RELEASE_VERSION
CAPY_COMPAT_OUT="$PWD/crates/layer-workspace/tests/compat/$CAPY_RELEASE_VERSION" \
  cargo test --locked -p layer-workspace --features native write_compat_fixtures -- --ignored
for crate in layer-core layer-ui layer-host; do
  CAPY_COMPAT_OUT="$PWD/crates/$crate/tests/compat/$CAPY_RELEASE_VERSION" \
    cargo test --locked -p "$crate" write_compat_fixtures -- --ignored
done
CAPY_COMPAT_OUT="$PWD/crates/layer-core/tests/compat/$CAPY_RELEASE_VERSION" \
  cargo test --locked -p layer-host write_app_preview_fixture -- --ignored
CAPY_BLESS=1 cargo test --locked -p layer-workspace --features native release_fixtures_load_without_loss
CAPY_BLESS=1 cargo test --locked -p layer-core -p layer-ui -p layer-host release_fixtures_load_without_loss
```

A patch release reuses the fixtures of the latest earlier release in its series
when none of `crates/layer-workspace`, `layer-core`, `layer-ui` and `layer-host`
changed since that release; the release workflow checks this before signing.
Minor and major releases always add their own.

Never point the generators at an existing release directory. Inputs cover saved
tools, commands, slots and panels; non-default palettes, brush and region
options; custom and edited included workspaces; layer/record kinds and native
sample depths; app-rendered previews; session history and UI membership; paper
and profile content/indexes; and exported workspace, toolbar and keymap files.
The UI generator also writes `saved-names.json`, the ledger of every saved
workspace enum name and ID, and `workspace-layout.json`, a layout and history
that use each of them. Keep unsupported files byte for byte. Follow the
[expectation review](testing.md#saved-data-compatibility), rerun without
`CAPY_BLESS`, and commit new inputs and reviewed expectations with the version and
the [compatibility explanation](../COMMIT_GUIDE.md#commit-messages).
Exercise upgrading and reopening private release stores on the affected hosts;
do not replace an old input with the new writer's output.

## Versions

The `[workspace.package]` table in the root `Cargo.toml` holds the one application
version. Every crate inherits it, the About page shows it, and each host derives
its own numbers from it at build time:

| Value | Rule | For 1.2.0 beta 1 | For 1.2.0 |
| --- | --- | --- | --- |
| Android `versionName`, About page, workspace snapshot version | The version or beta label | `1.2.0-beta.1` | `1.2.0` |
| Apple `CFBundleShortVersionString` | Plain `MAJOR.MINOR.PATCH` | `1.2.0` | `1.2.0` |
| Android `versionCode`, Apple `CFBundleVersion` | `major × 10,000,000 + minor × 100,000 + patch × 1,000 + slot` (`1–989` betas, `990` release, `991–999` reserved) | `10200001` | `10200990` |
| MSIX package version | `major.minor.patch.0` (releases only) | not uploaded | `1.2.0.0` |

- `Cargo.toml` always holds plain `MAJOR.MINOR.PATCH`, with `1 ≤ major ≤ 209`,
  `minor ≤ 99` and `patch ≤ 99`. `tools/build/build_number.py` is the single
  source of truth for store build numbers (`1–989` for `-beta.N`, `990` for the
  release, `991–999` reserved and unused).
- Text people read drops a zero patch part: the website's release headings and
  download buttons (`displayVersion` in capycanvas-web), GitHub release titles,
  store "What's New" text and release-note prose say "1.1" for `1.1.0`. Tags,
  `Cargo.toml`, the AppStream release version, package file names, store version
  fields, the About page and the website's file names, asset paths and anchors
  keep the full version.
- `main` carries the next minor version from the moment the previous release
  is tagged from it; patches set theirs on their release branch.
- About shows `CAPY_BETA_VERSION` (for example `1.2.0-beta.37`) when set, else
  the plain version when `CAPY_PUBLIC_RELEASE=true`, else a development version
  of the commit, with `*` when tracked files differ from it and `dbg` when
  unoptimized: `1.2.0-dev+12ae790db* dbg`. `CAPY_BETA_VERSION` also feeds the
  workspace store's snapshot version marker so each beta and release captures a
  version copy before writing. A copy that is not its own Git checkout, such as
  the Flatpak sandbox or a web deploy's archive, shows the plain version unless
  given `CAPY_SOURCE_REVISION` from `tools/build/source-revision.sh`.
- Every build that leaves the project, including a store test upload, gets a new
  build number. Stores reject a reused number, and a skipped number is harmless.
- The AppStream release entry's `<description>` holds the release notes: a short
  paragraph and a list of what changed, in words a painter knows. Linux software
  centers show it, the GitHub Release starts with it, and the release workflow
  refuses a release tag without it.

### Beta builds

Run **Actions → Push beta** (`.github/workflows/beta.yml`) to ship an on-demand
beta for any subset of native platforms (`android`, `ipad`, `mac`, `linux`,
`windows`). It checks that the target commit sits on `main` or `vX.Y`, creates
the next annotated `vX.Y.Z-beta.N` tag recording the selected platforms and
Play open-testing option, and dispatches `release.yml` on that tag with
`publish=true`.

- Every beta push asks for one `release` environment approval (builds and store
  uploads run in the same wave; a release asks for two, builds first and then
  all-or-nothing store uploads), builds only the selected platforms, and never
  creates a GitHub Release.
- Android uploads to Play internal testing, promotes to Play open testing by
  default (untick `play_open_testing` to keep the beta on internal testing only;
  promote later via **Actions → Promote Android testing release** on the beta
  tag), and publishes the Play-signed APK under
  `downloads.capycanvas.art/beta-downloads/android/index.html`. A Play upload
  fails while Google is still reviewing an earlier change, because commits use
  `ERROR_IF_IN_REVIEW`, so wait for the review and push the beta again.
- iPad uploads to TestFlight and runs `apps/layer-apple-gpu/testflight.py`
  to wait for processing, set `en-US` What's New notes, attach beta groups, and
  submit for external beta review when needed.
- Mac builds the Developer ID signed, notarized DMG named with the beta label
  (no Mac App Store build) and publishes it under
  `downloads.capycanvas.art/beta-downloads/mac/index.html`, plus a
  `capycanvas-beta-macos-arm64.dmg` copy of the newest one for the website to
  link. The beta is **Capy Canvas Beta** (`art.capycanvas.CapyCanvas.Beta`), so
  it keeps its own sandbox container and only adds itself to **Open With** for
  drawings.
- Linux exports the `beta` branch (`art.capycanvas.CapyCanvas//beta`) into an
  empty single-build repository and publishes it to
  `https://flatpak-beta.capycanvas.art` (`capycanvas-beta.flatpakref`, remote
  `capycanvas-beta`, R2 large files under `flatpak-beta/`). Testers switch back
  to stable with `flatpak make-current art.capycanvas.CapyCanvas stable`.
- Windows builds signed x64 and ARM64 NSIS installers and portable ZIPs named
  with the beta label (file version `X.Y.Z.N`, `DisplayVersion` `X.Y.Z-beta.N`,
  skipping MSIX) and publishes them under
  `downloads.capycanvas.art/beta-downloads/windows/index.html`, plus
  `capycanvas-beta-windows-{x64,arm64}-setup.exe` and
  `capycanvas-beta-windows-{x64,arm64}.zip` copies of the newest ones for
  the website to link. The beta installs beside the regular app as
  **Capy Canvas Beta**, keeps its settings under `CapyAtelier\CapyCanvas-Beta`
  (the ZIP too) and only adds itself to **Open with** for drawings.
- Web stays on its own **Deploy beta** workflow in `capycanvas-release`.
- Betas skip the saved-data fixture gate and are use at your own risk; workspace
  store version copies are taken before each new beta or release writes (up to
  10 retained copies).

## Continuous integration

Workflows run only on demand: push a version tag to release, or dispatch a
workflow with `gh workflow run <file> --ref <branch>`. Commits and pull requests
start nothing.

`.github/workflows/ci.yml` runs the window-free shared Rust suites, including the
localization catalogs, the Wasm consumer check, the Git hook tests and
`cargo deny`. Expensive
platform builds and the Arch development/runtime check run in the release
workflow instead. Release validation calls the same CI workflow, and
`codeql.yml` runs code scanning when dispatched.

### Release validation

A release is gated only on its packages. `release.yml` builds every platform
package with its own package checks, such as signing, notarization, disk image
verification, the MSIX archive test and a launch of the x64 MSIX and ZIP contents,
and store uploads and GitHub Release creation require all of them. The release
driver then runs the install and smoke check in
[step 4](#4-verify-the-exact-packages-and-beta-build) on the final binaries.

`.github/workflows/release-checks.yml` holds the full test suites. It runs on its
own by manual dispatch, not as part of a release. Manual dispatch defaults to
Windows-only checks; set `windows-only=false` for all of them. A failure there is
an app regression to fix on `main`; it doesn't hold a release whose packages
install and run.

| Job | Checks without a hardware GPU |
| --- | --- |
| Ordinary CI | Shared model suites, localization, Wasm, generated Apple project, Git hooks and licenses |
| Scripts | Python tests under build, Git, devices, Windows VM, visual and performance tools, prediction and Apple resources; the explicit Web Node unit suites, packaging/capture/report tests and isolated headless Chrome CDP tests |
| Renderer | CPU renderer models, shader and workgroup contracts, Android bridge tests, command inventory regressions and Windows bridge lint |
| Prediction | Prediction benchmark tests, optimized replay tools and the complete recorded stroke bank's analysis checks |
| Arch | Fresh package dependencies, the native input harness tests, the photo decoder and `layer-linux-common` tests, and independent ICC and JPEG references |
| Windows x64 and ARM64 | Packaging and native-process script tests, the GPU UI Release build with the `ctk-win32`, `layer-windows-gpu` and `layer-windows-common` tests, and their Clippy lint |

The Arch job builds the photo decoder in the library tests' profile so their
executable-relative helper lookup uses the matching binary.

The Android package job also builds its debug app and instrumentation APK and
runs debug/release lint. The instrumentation APK is retained but not executed:
those tests require hardware Vulkan.

The macOS job verifies the disk image before signing. Apple failure reports retain
the Cargo and bundle logs; Mac reports also include disk space, image
size, mounted-image state and disk-image creation and verification output.

The renderer job separates CPU models from Vulkan heap reporting on a Mesa
software adapter. Shader contract checks select individual CPU tests from modules
that also contain GPU tests.
Renderer
pixel/reference suites, GPU telemetry and timing, staged-startup qualification,
native canvas journeys, physical pen/touch, HDR, device loss and performance still
need the [checks for your change](testing.md) on appropriate hardware. WARP results do not
qualify hardware rendering or performance.

Run `node --test tools/build/release-workflow.test.mjs` when changing release
architectures, dependencies or publication gates. It executes the summary gate
with Python 3; set `PYTHON` to the interpreter's path when it is not available
as `python3`.

## Release workflow

`.github/workflows/release.yml` builds every package from a clean checkout with
the same scripts developers run and the Rust version pinned in the workflow:

| Job | Script | Output |
| --- | --- | --- |
| Linux | `packaging/flatpak/build.sh` and `packaging/flatpak/export.sh` with GNOME Platform and SDK 51 | `capycanvas-<version>-linux-x86_64.flatpak`; on a tag also `capycanvas.flatpakref` and `capycanvas-<version>-flatpak-repository.tar.zst` |
| Web | `node apps/layer-web-gpu/package.mjs` | `capycanvas-<version>-web.zip` |
| Android | `./gradlew :gpu:bundleRelease -PcapyAbi=arm64-v8a,x86_64 -PcapyReleaseIdentity` | `capycanvas-<version>-android.aab`; on a tag also a Play-signed `capycanvas-<version>-android.apk` without Play licensing checks |
| Windows x64 and ARM64 | `package.ps1 -Architecture x64` / `-Architecture arm64`, `package-msix.ps1`, `test-msix.ps1` and `package-installer.ps1` | Separate `capycanvas-<version>-windows-<architecture>.zip`, `-setup.exe` and `.msix` |
| macOS, iPadOS | `apps/layer-apple-gpu/release.sh mac`, `mac-store` and `ipad` | `capycanvas-<version>-macos-arm64.dmg`; private `mac-store-archive` and `ipad-archive`, uploaded separately on tag pushes |

The Apple jobs run on GitHub's `xcode-27` image: from April 2027, App Store
Connect accepts only iOS and iPadOS builds made with the iOS 27 SDK or later.
They release the ctk app in `apps/layer-apple-gpu` under
`art.capycanvas.CapyCanvas`. `release.sh` builds it with the `release-identity`
feature for the released minimums, macOS 15.0 and iPadOS 17.5, keeps its
debug information in the archive's `dSYMs` folder, and wraps it with
`bundle.sh`; `release_bundle.py` adds the `actool` icon catalog, localized
names, privacy manifest and notices, the minimum OS, version and toolchain
keys, and the Xcode archive's `Info.plist`. The Mac app is signed with
`apps/layer-apple-gpu/macOS/CapyCanvas.entitlements` and the hardened runtime.

Manual dispatch always validates and builds unsigned packages for every platform.
Only a version-tag push enables signing and publishing. CI checks that the tag
names the workspace version and its commit belongs to `main`. After validation
and every package succeed, `android-publish` uses the preserved AAB and
the `apple-publish` matrix exports the preserved iPad and Mac Store archives with
`release.sh <platform> publish`. Their success allows the draft GitHub Release.
Release downloads include only `-package` artifacts, keeping logs and both Store
archives out of public assets. The dry-run report includes both archive checksums;
it does not exercise Store signing or export. Upload success does not establish
Store processing, tester availability or App Review approval.

`release.sh mac` keeps the Developer ID signed, notarized DMG path. `mac-store`
signs the same sandboxed Mac app with Apple Development for
the archive; App Store export uses cloud distribution signing. The Store path
needs the API key's cloud-managed certificate permissions and Xcode-managed Mac
App Store provisioning. Read-only API authentication and an unsigned archive do
not verify those permissions. See Apple's [cloud-managed certificates](https://developer.apple.com/help/account/certificates/cloud-managed-certificates/)
and [Mac distribution signing](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac/).

On an Apple Silicon Mac, `release.sh mac-store` without `CAPY_APPLE_TEAM` builds
only an unsigned archive. With the signing variables below configured,
`release.sh mac-store export` exports an existing archive to a local Store
package without uploading. That signed export can update Apple signing resources;
run it only when signing is authorized. `publish` explicitly uploads the archive.

The Windows release matrix builds both targets on x64 runners, keeping the
signing plugin and SDK packaging tools on their host architecture. Each package
bundles the target's `CapyCanvas.exe`, `capy-photo-reader.exe`, DXC shader compiler and
Visual C++ runtime; packaging rejects mixed-architecture EXE/DLL payloads. CI separately
executes the ARM64 tests on `windows-11-arm`. A hosted software-adapter pass does
not qualify canvas behavior or performance on an ARM64 hardware GPU. Both test
and lint commands select the matrix's MSVC target explicitly, including when
the installed Rust host runs through emulation.

### Android APK

CI downloads and verifies a standalone Play-signed APK that opens without Google
services or Play licensing checks. The
[Android distribution guide](android.md#distribution-apk-verification) describes
protection settings, signing verification and local checks.

The Android job saves the `android-bundle-package` artifact before uploading to Play,
which consumes the version number. It saves the verified APK separately as
`android-apk-package` before internal rollout. If a later step fails, recover these
artifacts from that workflow run instead of rebuilding or uploading the same
version. `android_publish.py upload` checks Play's version and SHA-256 against
the saved AAB and reuses an identical existing upload. Both upload and promotion
refuse to cancel changes already in review. Retry APK download with
`android_apk.py download`; retry internal rollout with the promotion workflow
below. A code change still needs a new version.

An HTTP 5xx error from Play's commit is ambiguous: inspect bundles and tracks
through a fresh edit before retrying the upload with the saved AAB. Direct helper
calls require a privately supplied `TOKEN` environment variable; upload also
requires `NOTES` containing the shared AppStream notes. Set `CAPY_RELEASE_AAB`
to the recovered, hash-checked bundle, then use:

```bash
python3 tools/build/android_publish.py upload "$CAPY_RELEASE_VERSION" "$CAPY_RELEASE_AAB"
```

For an Android-only CI retry, rerun the failed `android-publish` job after the
original workflow finishes. It downloads the preserved `android-bundle-package`
without rebuilding. If `android-apk-package` already exists, preserve and
hash-check it before removing that specific artifact so the retry can save the
same artifact name. Keep successful Apple uploads out of the retry.

After testing the final internal build, check closed-track setup and review state.
When promotion is needed and no changes are in review, run **Promote Android
testing release** from its release tag with the tracks to promote: `alpha`
(closed testing), `beta` (open testing) and `production`. All the named tracks
get the existing bundle, with its release notes, in one edit, so Google reviews
them together:

```bash
gh workflow run android-promote.yml --repo capyatelier/capycanvas \
  --ref "$CAPY_RELEASE_TAG" -f tracks="alpha beta production"
```

A pre-release build goes to `alpha beta` only. A track needs its countries set in
Play Console before Google accepts a release there; the API can't set them. The
workflow also accepts `tracks=internal` to retry internal rollout without
uploading again. It uses the protected `release` environment, refuses to replace
a newer testing build and fails if Google already has changes in review. It
does not silently cancel a review or fall back to a draft. An API commit does
not establish review approval or tester availability: check Play Console and
install through Play with an enrolled tester account. Keep tester lists and
group membership configured in Play Console.

For an app still classified as a draft, Play can reject closed-track rollout
with `Only releases with status draft may be created on draft app.` Internal
testing remains available. Finish the app setup in Play Console, select the
tested bundle for the closed release, save it, and send the changes for review
from Publishing overview. Reuse the uploaded bundle; this does not need a new
build or version. A saved draft alone is not a review submission.

Confirm the exact version code and track in Play Console's Publishing overview.
With authorized Publisher API access, `GET
/androidpublisher/v3/applications/{packageName}/tracks/alpha/releases` reports
`releaseLifecycleState`: `RELEASE_LIFECYCLE_STATE_DRAFT` is not submitted,
`RELEASE_LIFECYCLE_STATE_IN_REVIEW` confirms submission, and
`RELEASE_LIFECYCLE_STATE_PUBLISHED` confirms rollout. The edit's `completed`
status alone does not prove any of these review states. Do not resubmit or
cancel an existing review just to check its status.

For an internal installation check, obtain the invitation from Internal
testing → Testers in Play Console. The general closed-testing opt-in URL is
not a substitute. Use the same enrolled Google account in the browser and Play
Store, allow enrollment to propagate, then confirm the installed version and
Play installer on a [reserved device](devices.md). A successful sideload does
not verify the Play installation journey. Keep the invitation and tester account
out of public test reports.

### Linux Flatpak

`packaging/flatpak/build.sh` builds against `org.gnome.Platform//51` and
`org.gnome.Sdk//51` with `apps/layer-linux-gpu/package.mjs`, which packages the
GPU UI client. `packaging/flatpak/export.sh` exports `art.capycanvas.CapyCanvas` on the
`stable` branch. Tagged CI builds sign the application commits and repository
summary with the release key and add the reference and repository archive; the
key's public half is `packaging/flatpak/release-key.asc`.

For local unsigned builds and runtime requirements, use the
[Linux packaging guide](linux.md#flatpak-runtime-and-portals).

Open the release's `capycanvas.flatpakref` in Fedora Software and choose Install,
or use `flatpak install capycanvas.flatpakref`, to download the application from
`https://flatpak.capycanvas.art`. The standalone
signed `capycanvas-<version>-linux-x86_64.flatpak` bundle installs the same
application and records that repository as its update source. Both include the
public key so Flatpak can verify repository signatures. Software manages later
updates according to its update settings; the command-line equivalent is
`flatpak update`.

Generate store images with the [native capture helpers](store-screenshots.md).
Artwork, recipes and published images belong in `capycanvas-web`; AppStream
references their public HTTPS URLs.

The repository archive contains the OSTree objects and metadata needed to serve
updates. The bundle and reference alone cannot supply a Flatpak repository.
Run for a published release's tag, `.github/workflows/published.yml` runs
`packaging/flatpak/publish.sh`, which downloads its repository archive, checks it against `SHA256SUMS`, writes the hosted
`capycanvas.flatpakref` and deploys the static Worker `capycanvas-flatpak` from
`packaging/flatpak/cloudflare/`. Files over Cloudflare's 25 MiB static-asset
limit go to `https://downloads.capycanvas.art/flatpak/<path>` in the R2 bucket
`capycanvas-downloads`, and `_redirects` sends their repository paths there;
Flatpak follows the redirect. Downloads serve only files listed in the bucket's
WAF allowlist, so the script runs `capycanvas-web`'s
`site/scripts/allow-downloads.mjs` from the checkout in `CAPYCANVAS_WEB` before
deploying. Only the latest published release
that is neither a draft nor a prerelease can deploy, so an older release cannot
replace the update source. Installations from 1.0.15 or earlier recorded
`https://capyatelier.github.io/capycanvas/flatpak`. GitHub Pages serves the
`gh-pages` branch there: a summary signed with the release key that moves those
installations to `https://flatpak.capycanvas.art` at their next `flatpak update`
or Software refresh. Keep that branch and Pages enabled; releases don't change
them.

### Signing credentials

The `release` environment holds the signing material; restrict it to `v*` tags
and require a maintainer's approval. The `cloudflare` environment, restricted to
`v*` tags and `main`, holds `CLOUDFLARE_API_TOKEN` (an account API token with
Workers Scripts, Workers R2 Storage and Zone WAF edit access) and
`CLOUDFLARE_ACCOUNT_ID` for `published.yml`.

| Name | Kind | Use |
| --- | --- | --- |
| `ANDROID_UPLOAD_KEYSTORE`, `ANDROID_UPLOAD_KEYSTORE_PASSWORD` | Secrets | Base64 PKCS12 upload keystore with the alias `upload`, and its password |
| `APPLE_API_KEY` | Secret | Base64 App Store Connect team API key (`.p8`) with the Admin role, for cloud signing, upload and notarization |
| `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID`, `APPLE_TEAM_ID` | Variables | That key's identifiers and the team |
| `APPLE_DEVELOPMENT_P12`, `APPLE_DEVELOPMENT_PASSWORD` | Secrets | Base64 PKCS12 Apple Development certificate with its private key, and its password, reused for iPad and Mac Store archives |
| `APPLE_DEVELOPER_ID_P12`, `APPLE_DEVELOPER_ID_PASSWORD` | Secrets | Base64 Developer ID Application certificate and its password; Xcode cannot cloud-sign Developer ID builds with an API key |
| `GCP_WORKLOAD_IDENTITY_PROVIDER`, `GCP_SERVICE_ACCOUNT` | Variables | The Google Cloud workload identity provider that trusts the `release` environment, and the service account it acts as; Play Console grants that account release access |
| `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` | Variables | The Microsoft Entra app the Windows job signs in as through OIDC; it holds the Artifact Signing Certificate Profile Signer role and trusts the `release` environment |
| `ARTIFACT_SIGNING_ENDPOINT`, `ARTIFACT_SIGNING_ACCOUNT`, `ARTIFACT_SIGNING_PROFILE` | Variables | The Azure Artifact Signing account's regional endpoint, its name and the Public Trust certificate profile |
| `FLATPAK_GPG_PRIVATE_KEY`, `FLATPAK_GPG_PASSPHRASE` | Secrets | ASCII-armored GPG private key, without base64 encoding, and its passphrase for signing Flatpak commits and the repository summary |
| `FLATPAK_GPG_FINGERPRINT` | Variable | The full fingerprint of the Flatpak release key; its public key is `packaging/flatpak/release-key.asc` |

Each Apple job imports its stored signing identity into a temporary keychain and
checks that the certificate has a valid private key before building. Signing
expressions reference each secret by name so the runner receives only explicitly
referenced secrets. A missing platform credential fails instead of selecting the
other platform's identity. The iPad and Mac Store archives reuse an Apple
Development identity; App Store export uses cloud distribution signing through
the API key. Retain the development identity across
runs: disposable runners otherwise create certificates whose private keys are
lost when the job ends. Rotate the stored identity before it expires, and revoke
an old certificate only after confirming no active developer or build uses it.

Locally, `CAPY_UPLOAD_KEYSTORE` and `CAPY_UPLOAD_KEYSTORE_PASSWORD` sign the
Android bundle, and `CAPY_APPLE_TEAM`, `CAPY_APPLE_KEY`, `CAPY_APPLE_KEY_ID` and
`CAPY_APPLE_ISSUER` make `release.sh` sign or notarize; `release.sh ipad publish`
and `release.sh mac-store publish` explicitly upload existing signed archives.
On a tag push, the Windows job passes Azure Artifact Signing's `signtool` plugin to the packagers'
`-SignArguments` ([Windows](windows.md#portable-zip)), signing the app
executables and the setup program; the Store signs the MSIX.

Keep encrypted backups of the private signing material and its passwords in
maintainer-controlled storage outside the checkout. The secret names above
describe what must be backed up, not where those backups live. Reuse working
signing identities; do not generate or revoke certificates to troubleshoot an
unrelated publishing error. Ignore rules help prevent accidental staging but
do not make a credential safe to publish.
