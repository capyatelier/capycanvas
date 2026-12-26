#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
state=$(realpath -m "${CAPY_FLATPAK_BUILD_DIR:-target/flatpak}")
export FLATPAK_USER_DIR=${FLATPAK_USER_DIR:-$state/installation}
test -f "$state/.capy-flatpak-build"
test -f "$state/app/metadata"
output="$root/dist/flatpak"
if [[ -e "$output" && ! -f "$output/.capy-flatpak-package" ]]; then
    echo "Refusing to replace an unmarked Flatpak package directory: $output" >&2
    exit 1
fi
rm -rf "$output"
mkdir -p "$output"
touch "$output/.capy-flatpak-package"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
if [[ -n "${CAPY_BETA_VERSION:-}" ]]; then
    python3 tools/build/build_number.py "$CAPY_BETA_VERSION" > /dev/null
    if [[ "$CAPY_BETA_VERSION" != "$version-beta."* ]]; then
        echo "CAPY_BETA_VERSION ($CAPY_BETA_VERSION) must match Cargo.toml ($version)" >&2
        exit 1
    fi
    label=$CAPY_BETA_VERSION
    branch=beta
    collection_id=art.capycanvas.Beta
    repo_title='Capy Canvas Beta'
    ref_title='Capy Canvas (Beta)'
    remote_name=capycanvas-beta
    ref_name=capycanvas-beta.flatpakref
    url=${CAPY_FLATPAK_REPO_URL:-https://flatpak-beta.capycanvas.art}
    prune=()
    rm -rf "$state/repository"
else
    label=$version
    branch=stable
    collection_id=art.capycanvas.Stable
    repo_title='Capy Canvas'
    ref_title='Capy Canvas'
    remote_name=capycanvas
    ref_name=capycanvas.flatpakref
    url=${CAPY_FLATPAK_REPO_URL:-https://flatpak.capycanvas.art}
    prune=(--prune --prune-depth=2)
fi
key="$state/release-key.gpg"
gpg --batch --yes --dearmor --output "$key" packaging/flatpak/release-key.asc
sign=()
origin=()
if [[ ${SIGNED:-false} == true ]]; then
    : "${FLATPAK_GPG_PRIVATE_KEY:?}" "${FLATPAK_GPG_PASSPHRASE:?}" "${FLATPAK_GPG_FINGERPRINT:?}"
    signing_home=$(mktemp -d "${RUNNER_TEMP:-$state}/flatpak-gpg.XXXXXX")
    trap 'gpgconf --homedir "$signing_home" --kill gpg-agent; rm -rf "$signing_home"' EXIT
    printf '%s\n' allow-preset-passphrase > "$signing_home/gpg-agent.conf"
    printf '%s\n' "$FLATPAK_GPG_PRIVATE_KEY" | gpg --homedir "$signing_home" --batch --import
    gpg --homedir "$signing_home" --batch --export "$FLATPAK_GPG_FINGERPRINT" > "$signing_home/public.gpg"
    cmp "$key" "$signing_home/public.gpg"
    while read -r grip; do
        printf '%s\n' "$FLATPAK_GPG_PASSPHRASE" | "$(gpgconf --list-dirs libexecdir)/gpg-preset-passphrase" \
            --homedir "$signing_home" --preset "$grip"
    done < <(gpg --homedir "$signing_home" --batch --with-colons --with-keygrip --list-secret-keys "$FLATPAK_GPG_FINGERPRINT" | awk -F: '$1 == "grp" {print $10}')
    sign=(--gpg-homedir="$signing_home" --gpg-sign="$FLATPAK_GPG_FINGERPRINT")
    origin=(--repo-url="$url" --gpg-keys="$key")
fi
flatpak build-export "${sign[@]}" --collection-id="$collection_id" "$state/repository" "$state/app" "$branch"
flatpak build-update-repo "${sign[@]}" --title="$repo_title" --default-branch="$branch" \
    --generate-static-deltas "${prune[@]}" "$state/repository"
flatpak build-bundle "${origin[@]}" --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$state/repository" "$output/capycanvas-$label-linux-x86_64.flatpak" art.capycanvas.CapyCanvas "$branch"
if [[ ${SIGNED:-false} == true ]]; then
    python3 packaging/flatpak/flatpakref.py "$key" "$url" "$output/$ref_name" "$branch" "$ref_title" "$remote_name"
    tar --zstd -cf "$output/capycanvas-$label-flatpak-repository.tar.zst" -C "$state" repository
fi
