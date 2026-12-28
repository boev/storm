#!/usr/bin/env bash
# Runs check.sh and reports the share of Rust lines that the tests run, also in the strm they start.
# Needs llvm-cov and llvm-profdata: rustup component add llvm-tools, or your system's LLVM.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d "${TMPDIR:-/tmp}/strm-coverage.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$work/target"}
PATH="$(rustc --print target-libdir)/../bin:$PATH"
# Counters live in the mapped file (%c), so a dashboard that a test kills still counts.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C instrument-coverage -C llvm-args=-runtime-counter-relocation"
export LLVM_PROFILE_FILE="$work/%p-%c.profraw"
./check.sh

objects=(-object "$CARGO_TARGET_DIR/debug/strm")
while read -r binary; do objects+=(-object "$binary"); done < <(
  cargo test --locked --offline --no-run --message-format=json 2>/dev/null | jq -r 'select(.executable and .profile.test) | .executable')
find "$work" -maxdepth 1 -name '*.profraw' >"$work/list"
# A process that was killed while it started leaves an empty file.
llvm-profdata merge -sparse --failure-mode=all -f "$work/list" -o "$work/all" 2>/dev/null
percent=$(llvm-cov export -summary-only -instr-profile "$work/all" "${objects[@]}" \
  -ignore-filename-regex='(/tests/|/\.cargo/|/rustc/)' | jq -r '.data[0].totals.lines.percent | floor')
echo "Rust lines run by the tests: $percent%"
[ -z "${GITHUB_OUTPUT:-}" ] || echo "percent=$percent" >>"$GITHUB_OUTPUT"
