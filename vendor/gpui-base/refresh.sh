#!/usr/bin/env bash
#
# Rebuild the vendored gpui-base copy from a verified published archive.
#
# Usage:
#   vendor/gpui-base/refresh.sh <version> <sha256>
#
# Apply the patches in order and leave patch-specific .rej files for manual porting.

set -euo pipefail

version="${1:-}"
checksum="${2:-}"
if [[ $# != 2 || ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$checksum" =~ ^[0-9a-f]{64}$ ]]; then
    echo "usage: $0 <version> <sha256>" >&2
    echo "Use the version's cksum from https://index.crates.io/gp/ui/gpui-base or the current checksum in VENDOR.md." >&2
    exit 1
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$here/../.." && pwd)"
crate="gpui-base-$version"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "Fetching $crate"
cd "$work"
curl -fsSL "https://static.crates.io/crates/gpui-base/$crate.crate" -o "$crate.crate" || exit 1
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

# Each patch uses the tree produced by its predecessors.
patches=(
    b01-cursor-shape.patch
    b02-columnar-selection.patch
    b03-selected-nonempty-ranges.patch
    b04-visual-caret.patch
    b05-edit-anchors.patch
    b06-edit-groups.patch
    b08-block-caret.patch
    b09-statement-gutter.patch
    b10-selection-occurrences.patch
    b11-search-moves-cursor.patch
    b12-line-breaks.patch
    b13-focus-trap-forwarding.patch
    b14-resizable-first-frame.patch
    b16-single-line-decorations.patch
    b17-markdown-test-fixture.patch
    b18-tab-cycles-completion.patch
    b19-search-reversed.patch
    b20-caret-placed-event.patch
    k01-scroll-bounce-default.patch
    b07-active-composition.patch
)

cd "$repo_root"
tagged_rejects=()
apply_failed=0
for patch in "${patches[@]}"; do
    echo "Applying $patch"
    git apply -p1 --directory=vendor/gpui-base --reject "vendor/gpui-base/patches/$patch" || apply_failed=1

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
