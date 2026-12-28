#!/usr/bin/env bash
# Build and rehearse a native candidate. Never upload, publish or switch launchers.
set -euo pipefail
umask 077
export LC_ALL=C.UTF-8
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
source_checks=yes
if [[ ${1:-} == --package-only ]]; then source_checks=no; shift; fi
arch=${1:-$(uname -m)}
if [[ $# -gt 2 || $arch != "$(uname -m)" || ! $arch =~ ^(x86_64|aarch64)$ ]]; then
  echo 'Usage: bash strm/release-check.sh [--package-only] [NATIVE_ARCH [NEW_OUTPUT_DIR]]' >&2
  exit 2
fi
out=${2:-dist}
[[ ! -e $out && ! -L $out ]] || { echo 'Choose a new output directory' >&2; exit 2; }
status=$(git status --porcelain)
[[ -z $status ]] || { echo 'Use a clean numbered checkout' >&2; exit 1; }
work=$(mktemp -d)
work=$(realpath "$work")
trap 'rm -rf -- "$work"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$work/target}
unset STRM_BIN STRM_PINNED_OMP STRM_DEV_BUILD STRM_DEV_DIRTY STRM_BOARD_SANDBOX

source_journeys() {
  echo '== Source: Rust, extension and development startup =='
  STRM_BOARD_REQUIRE_HOST_SCENARIOS=1 strm/check.sh
  node --experimental-default-type=module --test controller/tests/*.test.mjs
  STRM_DEV_BUILD=1 STRM_DEV_DIRTY=0 cargo test --manifest-path strm/Cargo.toml \
    --locked --offline --test cli -- dev_startup_menu start_screen overview_check
}

build_package() {
  local target=$arch-unknown-linux-musl
  echo "== Static Linux build: $target =="
  cargo rustc --manifest-path strm/Cargo.toml --offline --locked --release --target "$target" \
    --bin strm -- -C linker=rust-lld -C strip=symbols
  local binary=$CARGO_TARGET_DIR/$target/release/strm
  "$binary" --version
  local epoch
  epoch=$(git log -1 --format=%ct)
  SOURCE_DATE_EPOCH=$epoch bash strm/package-linux.sh "$arch" "$binary" "$work/dist"
  (cd "$work/dist" && sha256sum --strict -c *.sha256)
  sha256sum "$binary" "$work"/dist/*.tar.gz
}

install_package() {
  echo '== Fresh managed install =='
  local archive home=$work/home version
  archive=$(realpath "$work"/dist/*.tar.gz)
  tar -xzf "$archive" -C "$work" bin/strm lock.json LICENSE LICENSE-MIT licenses themes/Archivo-OFL.txt
  cmp LICENSE "$work/LICENSE"
  cmp LICENSE-MIT "$work/LICENSE-MIT"
  cmp controller/themes/Archivo-OFL.txt "$work/themes/Archivo-OFL.txt"
  cmp strm/licenses/musl-COPYRIGHT "$work/licenses/musl-COPYRIGHT"
  version=$(jq -er .version "$work/lock.json")
  mkdir -p "$home/.config/storm" "$store" "$work/managed-tmp" "$work/pinned-tmp" "$work/test-home"
  printf 'version: 1\nupdate: {on_start: off}\n' > "$home/.config/storm/storm.yml"
  # Optional, trusted local cache for offline rehearsals. CI always installs cold.
  if [[ -n ${STRM_RELEASE_TOOLS:-} ]]; then
    [[ -z ${CI:-} ]] || { echo 'CI requires a cold install' >&2; exit 1; }
    mkdir "$store/tools"
    local tool pin
    for tool in omp rtk gitleaks; do
      pin=$(jq -er --arg tool "$tool" '.tools[$tool].version' "$work/lock.json")
      mkdir "$store/tools/$tool"
      cp -r -- "$STRM_RELEASE_TOOLS/$tool/$pin" "$store/tools/$tool/"
    done
  fi
  (cd "$work" && env -i HOME="$home" PATH=/usr/bin:/bin bin/strm __install-archive \
    "$version" "$(cut -d' ' -f1 dist/*.sha256)" "$archive" --yes --no-setup)
  cmp "$work/bin/strm" "$store/current/bin/strm"
  cmp "$work/lock.json" "$store/current/lock.json"
}

# The old release checks the new package with its own rules, so its own installer has to accept it.
update_public_release() {
  echo '== Update from the latest public release =='
  if [[ -n ${STRM_RELEASE_TOOLS:-} ]]; then echo 'SKIP: offline rehearsal'; return; fi
  local latest old=$work/old home=$work/old-home archive sum version published settings
  latest=$(sed -n 's/^repository = "\(.*\)"$/\1/p' strm/Cargo.toml)/releases/latest/download
  version=$(jq -er .version "$work/lock.json")
  mkdir -p "$old" "$home/.config/storm" "$home/.local/share/storm-next"
  cp -r -- "$store/tools" "$home/.local/share/storm-next/"
  curl -fsSL --proto '=https' --max-time 120 -o "$old/SHA256SUMS" "$latest/SHA256SUMS"
  read -r sum archive < <(grep -E "^[0-9a-f]{64}  strm-ai-[0-9.]+-linux-$arch-musl\.tar\.gz\$" "$old/SHA256SUMS")
  published=${archive#strm-ai-}
  published=${published%%-*}
  if [[ $published == "$version" ]]; then echo "SKIP: $version is already public"; return; fi
  curl -fsSL --proto '=https' --max-time 300 -o "$old/$archive" "$latest/$archive"
  (cd "$old" && echo "$sum  $archive" | sha256sum --strict -c - && tar -xzf "$archive" bin/strm)
  settings=$home/.config/storm/storm.yml
  printf '# Keep this note\nversion: 1\nupdate: {on_start: off}\nview: detailed\n' > "$settings"
  cp "$settings" "$old/storm.yml"
  managed() { (cd "$home" && env -i HOME="$home" PATH="$home/.local/bin:/usr/bin:/bin" "$@"); }
  managed "$old/bin/strm" __install-archive "$published" "$sum" "$old/$archive" --yes --no-setup
  managed strm --version | grep -F " $published "
  managed strm __install-archive "$version" "$(cut -d' ' -f1 "$work"/dist/*.sha256)" \
    "$(realpath "$work"/dist/*.tar.gz)" --yes --no-setup
  managed strm --version | grep -F " $version "
  cmp "$old/storm.yml" "$settings"
  managed strm config --json | jq -e '.effective.view == "detailed"' >/dev/null
  managed strm ai --new --dry-run >/dev/null
}

offline() {
  bwrap --unshare-all --new-session --die-with-parent --clearenv --cap-drop ALL \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --dev /dev --proc /proc --tmpfs /tmp \
    --ro-bind "$root" "$root" --bind "$work" "$work" --chdir "$work" \
    --setenv LANG C.UTF-8 --setenv TERM xterm-256color --setenv PATH /usr/bin:/bin "$@"
}

check_journeys() {
  echo '== Managed launcher: setup, doctor, dry run and first chat =='
  offline --setenv HOME "$work/home" --setenv TMPDIR "$work/managed-tmp" \
    --setenv PATH "$work/home/.local/bin:/usr/bin:/bin" -- \
    python3 "$root/strm/tests/fixtures/first-chat.py" strm
  echo '== Pinned engine: first chat, provider handoff, resume, MCP and board =='
  local driver omp
  driver=$(cargo test --manifest-path strm/Cargo.toml --locked --offline --test cli --no-run \
    --message-format=json-render-diagnostics | jq -ser '
      [.[] | select(.target.name == "cli" and .executable) | .executable]
      | if length == 1 then .[0] else error("Expected one CLI test driver") end')
  omp=$(jq -er .tools.omp.version "$work/lock.json")
  offline --setenv HOME "$work/test-home" --setenv TMPDIR "$work/pinned-tmp" \
    --setenv STRM_BIN "$work/bin/strm" --ro-bind "$driver" /test-cli -- \
    bash "$root/strm/tests/check-pinned.sh" "$store/tools/omp/$omp/omp" /test-cli
}

store=$work/home/.local/share/storm-next
if [[ $source_checks == yes ]]; then source_journeys; fi
build_package
install_package
update_public_release
check_journeys
mkdir -- "$out"
cp -- "$work"/dist/* "$out/"
echo "Passed: $arch candidate in $out"
