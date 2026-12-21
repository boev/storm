#!/usr/bin/env bash
# A numbered build belongs to one trunk commit. Rebuilding it is idempotent.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
mode=${1:-check}
case $mode in
  next) base=HEAD ;;
  check) base=HEAD^ ;;
  *) echo 'Usage: bash strm/build-version.sh [next|check]' >&2; exit 2 ;;
esac

fail() { echo "STRM version: $*" >&2; exit 1; }
manifest_version() { sed -n 's/^version = "\(.*\)"$/\1/p'; }
previous=$(git show "$base:./strm/Cargo.toml" | manifest_version) || fail 'Need the build commit and its parent.'
[[ $previous =~ ^([0-9]+\.[0-9]+)\.([0-9]+)$ ]] || fail 'Expected a numeric release version.'
next=${BASH_REMATCH[1]}.$((10#${BASH_REMATCH[2]} + 1))
if [[ $mode == check ]]; then
  git diff --quiet HEAD -- strm/Cargo.toml strm/Cargo.lock controller/lock.json ||
    fail 'Commit the three version files with the build.'
fi
version=$(manifest_version < strm/Cargo.toml)
locked=$(sed -n '/^name = "strm"$/{n;p;}' strm/Cargo.lock | manifest_version)
controller=$(sed -n 's/^  "version": "\([^"]*\)",$/\1/p' controller/lock.json)
[[ $version == "$locked" && $version == "$controller" ]] || fail 'Cargo.toml, Cargo.lock and controller/lock.json disagree.'

if [[ $mode == next && $version == "$previous" ]]; then
  sed -i "s/^version = \".*\"$/version = \"$next\"/" strm/Cargo.toml
  sed -i "/^name = \"strm\"$/{n;s/^version = .*/version = \"$next\"/;}" strm/Cargo.lock
  sed -i "s/^  \"version\": \"[^\"]*\",$/  \"version\": \"$next\",/" controller/lock.json
  version=$next
fi
[[ $version == "$next" ]] || fail "Expected $next, found $version. Run bash strm/build-version.sh next before committing a new build."
printf '%s\n' "$version"
