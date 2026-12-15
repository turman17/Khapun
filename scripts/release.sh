#!/usr/bin/env bash
# Cut a release: stamp the version everywhere, date the CHANGELOG, commit and tag.
#
#   scripts/release.sh <version> [--dry-run]
#
# Stamps package.json, src-tauri/Cargo.toml, src-tauri/Cargo.lock and src-tauri/tauri.conf.json,
# moves CHANGELOG.md [Unreleased] to [<version>] - <today>, commits "chore(release): v<version>"
# and creates the tag v<version>. It never pushes: it prints the push command, and the tag push
# starts .github/workflows/release.yml. --dry-run checks and prints the plan, changing nothing.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { echo "usage: scripts/release.sh <version> [--dry-run]" >&2; exit 2; }

version=""
dry_run=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    -*) usage ;;
    *) [ -z "$version" ] || usage; version="$arg" ;;
  esac
done
[ -n "$version" ] || usage
version="${version#v}"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "error: '$version' is not a semver version (e.g. 0.1.0)" >&2
  exit 2
fi
tag="v$version"
today=$(date +%Y-%m-%d)

problems=()
branch=$(git rev-parse --abbrev-ref HEAD)
[ "$branch" = "main" ] || problems+=("not on main (on $branch)")
[ -z "$(git status --porcelain)" ] || problems+=("working tree is not clean")
! git rev-parse -q --verify "refs/tags/$tag" > /dev/null || problems+=("tag $tag already exists")
grep -q '^## \[Unreleased\]' CHANGELOG.md || problems+=("CHANGELOG.md has no ## [Unreleased] section")
! grep -q "^## \[$version\]" CHANGELOG.md || problems+=("CHANGELOG.md already has a [$version] section")
unreleased=$(awk '/^## \[Unreleased\]/ { f = 1; next } f && /^## \[/ { exit } f' CHANGELOG.md)
grep -q '[^[:space:]]' <<< "$unreleased" || problems+=("CHANGELOG.md [Unreleased] is empty")

current=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' src-tauri/tauri.conf.json)
echo "release $tag (current version $current)"
echo "  stamp $version into package.json, src-tauri/Cargo.toml, src-tauri/Cargo.lock, src-tauri/tauri.conf.json"
echo "  CHANGELOG.md: [Unreleased] -> [$version] - $today"
echo "  commit 'chore(release): $tag' and tag $tag"

if [ ${#problems[@]} -gt 0 ]; then
  for p in "${problems[@]}"; do echo "  ! $p" >&2; done
  if [ $dry_run -eq 0 ]; then
    echo "error: fix the above first" >&2
    exit 1
  fi
fi

if [ $dry_run -eq 1 ]; then
  echo "dry run: nothing changed"
  exit 0
fi

# The first `"version":` / `version =` in each file is the app's own (Cargo.lock: the khapun package).
perl -0pi -e "s/\"version\": \"[^\"]*\"/\"version\": \"$version\"/" package.json src-tauri/tauri.conf.json
perl -0pi -e "s/^version = \"[^\"]*\"/version = \"$version\"/m" src-tauri/Cargo.toml
perl -0pi -e "s/(name = \"khapun\"\nversion = )\"[^\"]*\"/\$1\"$version\"/" src-tauri/Cargo.lock
perl -0pi -e "s/^## \[Unreleased\]\n/## [Unreleased]\n\n## [$version] - $today\n/m" CHANGELOG.md
# README download links name the asset version.
perl -0pi -e "s/Khapun_\\d+\\.\\d+\\.\\d+_/Khapun_${version}_/g" README.md
perl -0pi -e "s/Latest: \\*\\*v[0-9.]+\\*\\*/Latest: **v${version}**/" README.md

for f in package.json src-tauri/tauri.conf.json; do
  grep -q "\"version\": \"$version\"" "$f" || { echo "error: failed to stamp $f" >&2; exit 1; }
done
grep -q "^version = \"$version\"" src-tauri/Cargo.toml || { echo "error: failed to stamp Cargo.toml" >&2; exit 1; }

git add package.json src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json CHANGELOG.md README.md
git commit -q -m "chore(release): $tag"
git tag -a "$tag" -m "Khapun $version"

echo "done. Push to build the draft release:"
echo "  git push origin main $tag"
