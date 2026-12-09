#!/bin/sh
# Every connector's version is in its manifest.yaml; a release tags
# <id>/v<version>. This fails when a connector changed since its latest tag
# but its version didn't, when a version goes backwards, or when the
# CHANGELOG has no entry for it. Version 0.0.0 means never released.
#
#   scripts/version-check.sh            # every connector
#   scripts/version-check.sh neon slack # these
set -eu

cd "$(dirname "$0")/.."

ids="$*"
[ -n "$ids" ] || ids=$(ls -d apps/*/manifest.yaml | xargs -n1 dirname | xargs -n1 basename)

failed=0

fail() {
  echo "$1: $2"
  failed=1
}

for id in $ids; do
  dir="apps/$id"
  version=$(sed -n 's/^version: *//p' "$dir/manifest.yaml")

  if [ "$version" = "0.0.0" ]; then
    continue
  fi

  if ! grep -q "^## $version\$" "$dir/CHANGELOG.md" 2>/dev/null; then
    fail "$id" "CHANGELOG.md has no '## $version' entry"
  fi

  tag=$(git tag -l "$id/v*" --sort=-v:refname | head -n 1)

  if [ -z "$tag" ]; then
    continue
  fi

  released=${tag#"$id/v"}

  # A SCIM connector without a crate ships the shared plugin: it changes too.
  paths="$dir"
  if [ ! -f "$dir/Cargo.toml" ] && grep -q '^scim:' "$dir/manifest.yaml"; then
    paths="$dir apps/scim/src apps/scim/Cargo.toml"
  fi

  if [ "$version" = "$released" ]; then
    # shellcheck disable=SC2086
    if ! git diff --quiet "$tag" -- $paths; then
      fail "$id" "changed since $tag, but its version is still $version"
    fi

    continue
  fi

  newest=$(printf '%s\n%s\n' "$released" "$version" | sort -V | tail -n 1)

  if [ "$newest" != "$version" ]; then
    fail "$id" "version $version is older than the released $released"
  fi
done

if [ "$failed" -ne 0 ]; then
  exit 1
fi

echo "versions ok"
