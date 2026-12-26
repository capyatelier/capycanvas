#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
repository=capyatelier/capycanvas
allow_downloads=${CAPYCANVAS_WEB:?Set CAPYCANVAS_WEB to a capycanvas-web checkout}/site/scripts/allow-downloads.mjs
wrangler=(npx --yes wrangler@4.160.0)
work=$root/target/flatpak-publish
rm -rf "$work"
mkdir -p "$work/downloads" "$work/assets"

beta=false
if [[ ${1:-} == --beta ]]; then
    beta=true
    artifact_dir=${2:?Usage: publish.sh --beta ARTIFACT_DIR}
    url=https://flatpak-beta.capycanvas.art
    large_files_prefix=flatpak-beta
    large_files=capycanvas-downloads/$large_files_prefix
    large_files_url=https://downloads.capycanvas.art/$large_files_prefix
    config=packaging/flatpak/cloudflare/wrangler-beta.jsonc
    branch=beta
    ref_title='Capy Canvas (Beta)'
    remote_name=capycanvas-beta
    ref_name=capycanvas-beta.flatpakref
    shopt -s nullglob
    tarballs=("$artifact_dir"/*-flatpak-repository.tar.zst)
    shopt -u nullglob
    if (( ${#tarballs[@]} != 1 )); then
        echo "Expected exactly one Flatpak repository tarball in $artifact_dir, found ${#tarballs[@]}" >&2
        exit 1
    fi
    tar --zstd -xf "${tarballs[0]}" --strip-components=1 -C "$work/assets"
else
    url=https://flatpak.capycanvas.art
    large_files_prefix=flatpak
    large_files=capycanvas-downloads/$large_files_prefix
    large_files_url=https://downloads.capycanvas.art/$large_files_prefix
    config=packaging/flatpak/cloudflare/wrangler.jsonc
    branch=stable
    ref_title='Capy Canvas'
    remote_name=capycanvas
    ref_name=capycanvas.flatpakref
    latest=$(gh api "repos/$repository/releases/latest" --jq .tag_name)
    tag=${1:-$latest}
    if [[ $tag != "$latest" ]]; then
        echo "Only the latest stable release ($latest) can update Flatpak, not $tag" >&2
        exit 1
    fi
    gh release download "$tag" --repo "$repository" --dir "$work/downloads" \
        --pattern '*-flatpak-repository.tar.zst' --pattern SHA256SUMS
    (cd "$work/downloads" && grep -- '-flatpak-repository\.tar\.zst$' SHA256SUMS | sha256sum --check)
    tar --zstd -xf "$work"/downloads/*-flatpak-repository.tar.zst --strip-components=1 -C "$work/assets"
fi

gpg --batch --yes --dearmor --output "$work/release-key.gpg" packaging/flatpak/release-key.asc
python3 packaging/flatpak/flatpakref.py "$work/release-key.gpg" "$url" "$work/assets/$ref_name" "$branch" "$ref_title" "$remote_name"
printf '%s\n' "/$ref_name" '  Content-Type: application/vnd.flatpak.ref' > "$work/assets/_headers"
uploaded_keys=()
while IFS= read -r -d '' file; do
    path=${file#"$work/assets/"}
    if [[ $path != objects/* && $path != deltas/* ]]; then
        echo "Only content-addressed repository files can be served from R2: $path" >&2
        exit 1
    fi
    "${wrangler[@]}" r2 object put "$large_files/$path" --remote --file "$file" \
        --content-type application/octet-stream --cache-control 'public, max-age=31536000, immutable' --config "$config"
    uploaded_keys+=("$large_files_prefix/$path")
    printf '/%s %s/%s 302\n' "$path" "$large_files_url" "$path" >> "$work/assets/_redirects"
    rm "$file"
done < <(find "$work/assets" -type f -size +25M -print0)
node "$allow_downloads"
"${wrangler[@]}" deploy --config "$config"
if [[ $beta == true ]]; then
    node tools/build/cloudflare_r2.mjs prune "$large_files_prefix/" ${uploaded_keys[@]+"${uploaded_keys[@]}"}
    node "$allow_downloads"
fi
