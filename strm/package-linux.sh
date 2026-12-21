#!/usr/bin/env bash
set -euo pipefail
umask 077

if [[ $# != 3 ]]; then
  echo 'Usage: bash package-linux.sh ARCH STATIC_BINARY OUTPUT_DIRECTORY' >&2
  exit 2
fi
arch=$1
binary=$2
out=$3
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
case $arch in
  x86_64) machine='Advanced Micro Devices X86-64' ;;
  aarch64) machine='AArch64' ;;
  *) echo 'Unsupported Linux architecture' >&2; exit 2 ;;
esac
bash "$root/strm/build-version.sh" check
# Never package developer-local skills, overrides or untracked library files.
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/source"
git -C "$root" archive HEAD -- LICENSE LICENSE-MIT strm/licenses \
  controller/catalog/index.json controller/catalog/skills/{strm-setup,strm-playbook,trunk-based-dev}/SKILL.md \
  controller/specialists controller/templates controller/policies \
  controller/themes/{dusk.json,progress.palette.json,Archivo-OFL.txt} \
  controller/lib controller/CHANGELOG.md controller/lock.json \
  packs/board/SKILL.md strm/Cargo.toml strm/systemd | tar -xf - -C "$work/source"
cargo metadata --offline --locked --format-version 1 --manifest-path "$root/strm/Cargo.toml" \
  --filter-platform "$arch-unknown-linux-musl" |
  jq -er '.packages[] | select(.source != null) | [.name, .version, .manifest_path] | @tsv' > "$work/crates"
root="$work/source"
version=$(jq -er '.version | select(test("^[0-9]+\\.[0-9]+\\.[0-9]+$"))' "$root/controller/lock.json")
test "$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/strm/Cargo.toml")" = "$version"
LC_ALL=C readelf -hW "$binary" | grep -Eq "Machine:[[:space:]]+$machine$"
program_headers=$(LC_ALL=C readelf -lW "$binary")
dynamic=$(LC_ALL=C readelf -dW "$binary")
if [[ $program_headers == *INTERP* || $dynamic == *'(NEEDED)'* ]]; then
  echo 'STRM Linux release must not require a dynamic loader' >&2
  exit 1
fi
test -s "$root/controller/templates/board/coding-skills.txt"
jq -e '(.skills | map(.name) | sort) == ["strm-playbook","strm-setup","trunk-based-dev"]' \
  "$root/controller/catalog/index.json" >/dev/null
for skill in strm-setup strm-playbook trunk-based-dev; do
  test -s "$root/controller/catalog/skills/$skill/SKILL.md"
done
mkdir -p "$work/package/bin" "$work/package/lib" "$out"
install -m 755 "$binary" "$work/package/bin/strm"
install -m 644 "$root"/LICENSE{,-MIT} "$work/package/"
notices="$work/package/licenses"
mkdir "$notices"
install -m 644 "$root/strm/licenses/musl-COPYRIGHT" "$notices/"
printf '%s\n' 'Rust standard library: Copyright (c) The Rust Project Contributors. Apache-2.0 (see LICENSE).' > "$notices/Rust"
while IFS=$'\t' read -r crate revision manifest; do
  dir=${manifest%/*}
  dest="$notices/$crate-$revision"
  mkdir "$dest"
  for notice in "$dir"/{LICENSE*,COPYRIGHT,NOTICE*}; do
    [[ -f $notice && ! -L $notice ]] || continue
    install -m 644 "$notice" "$dest/"
  done
  compgen -G "$dest/LICENSE*" >/dev/null || { echo "Missing license: $crate $revision" >&2; exit 1; }
done < "$work/crates"
for name in catalog specialists templates themes policies; do
  cp -r -- "$root/controller/$name" "$work/package/"
done
install -D -m 644 "$root/packs/board/SKILL.md" "$work/package/packs/board/SKILL.md"
jq -e --arg platform "linux-$arch-musl" '
  {schema, version, platform: $platform} + (.platforms[$platform] | {tools, archive_sizes})
  | select(.schema == 1 and (.tools | keys) == ["gitleaks", "omp", "rtk"])
  | select(all(.tools | to_entries[];
      .value.executable == .key and (.value.version | test("^(0|[1-9][0-9]*)(\\.(0|[1-9][0-9]*)){2}$"))
      and (.value.sha256 | test("^[0-9a-f]{64}$")) and (.value.url | test("^https://[^[:space:]{}]+$"))))
  | select(all((.tools.omp.size, .archive_sizes.rtk, .archive_sizes.gitleaks);
      type == "number" and . == floor and . > 0 and . <= 536870912))
' "$root/controller/lock.json" > "$work/package/lock.json"
install -m 644 "$root/controller/CHANGELOG.md" "$work/package/CHANGELOG.md"
for path in "$root/controller/lib/"*.js "$root/controller/lib/"*.mjs; do
  install -m 644 "$path" "$work/package/lib/"
done
install -m 644 "$root"/strm/systemd/*.{service,timer} "$work/package/"
name="strm-ai-$version-linux-$arch-musl.tar.gz"
(cd "$work/package"; LC_ALL=C tar --format=gnu --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" \
  --owner=0 --group=0 --numeric-owner --mode='u+rwX,go+rX,go-w' -cf - -- *) | gzip -n > "$work/$name"
install -m 644 "$work/$name" "$out/$name"
(cd "$out"; sha256sum -- "$name" > "$name.sha256")
