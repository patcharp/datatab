#!/usr/bin/env bash
#
# Rebuild the vendored gpui-pre-linux copy from a verified published archive.
#
# Usage:
#   vendor/gpui-pre-linux/refresh.sh <version> <sha256>
#
# Apply the patches in order and leave patch-specific .rej files for manual porting.

set -euo pipefail

version="${1:-}"
checksum="${2:-}"
if [[ $# != 2 || ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$checksum" =~ ^[0-9a-f]{64}$ ]]; then
    echo "usage: $0 <version> <sha256>" >&2
    echo "Use the version's cksum from https://index.crates.io/gp/ui/gpui-pre-linux or the current checksum in VENDOR.md." >&2
    exit 1
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$here/../.." && pwd)"
crate="gpui-pre-linux-$version"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "Fetching $crate"
cd "$work"
curl -fsSL "https://static.crates.io/crates/gpui-pre-linux/$crate.crate" -o "$crate.crate" || exit 1
printf '%s  %s\n' "$checksum" "$crate.crate" | sha256sum -c - || exit 1
tar -xzf "$crate.crate"
source_dir="$work/$crate"
if [[ ! -d "$source_dir/src" || ! -f "$source_dir/Cargo.toml" ]]; then
    echo "error: $crate.crate is missing src/ or Cargo.toml" >&2
    exit 1
fi

echo "Rebuilding $here"
find "$here" -mindepth 1 -maxdepth 1 ! -name VENDOR.md ! -name refresh.sh ! -name patches -exec rm -rf -- {} +
cp -a "$source_dir/." "$here/"
# The vendored copy has never carried this archive metadata.
rm -f "$here/.cargo_vcs_info.json"

# Each patch uses the tree produced by its predecessors.
patches=(
    l01-keymap-keeps-modifiers.patch
    l02-frames-without-callbacks.patch
)

cd "$repo_root"
tagged_rejects=()
apply_failed=0
for patch in "${patches[@]}"; do
    echo "Applying $patch"
    git apply -p1 --directory=vendor/gpui-pre-linux --reject "vendor/gpui-pre-linux/patches/$patch" || apply_failed=1

    # A later patch can reject a hunk in the same file. Preserve both rejects.
    stem="${patch%.patch}"
    tagged_rejects+=(! -name "*.$stem.rej")
    while IFS= read -r -d '' reject; do
        mv "$reject" "${reject%.rej}.$stem.rej"
    done < <(find "$here" -name '*.rej' "${tagged_rejects[@]}" -print0)
done

rejects="$(find "$here" -name '*.rej')"
if [[ -n "$rejects" ]]; then
    echo "Rejected hunks need a manual port (see VENDOR.md):"
    echo "$rejects"
    exit 2
fi
if (( apply_failed )); then
    echo "error: git apply failed without writing a reject file" >&2
    exit 1
fi

echo 'Keep the root [patch.crates-io] path entry. Move each registry crate in the family with'
echo '$H cargo update -p <crate> --precise <version>, then run the checks in VENDOR.md.'
