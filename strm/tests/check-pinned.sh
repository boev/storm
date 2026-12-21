#!/usr/bin/env bash
# Run inside the loopback-only CI namespace, after fetching build dependencies.
set -euo pipefail
cd "$(dirname -- "$0")/.."
python3 -c 'import socket; assert {name for _, name in socket.if_nameindex()} == {"lo"}'
pin=$(jq -ec --arg target "linux-$(uname -m)-musl" '.platforms[$target].tools.omp' ../controller/lock.json)
version=$(jq -er .version <<<"$pin")
test "$(stat -Lc %s "$1")" = "$(jq -er .size <<<"$pin")"
echo "$(jq -er .sha256 <<<"$pin")  $1" | sha256sum -c -
catalog_home=$(mktemp -d)
trap 'rm -rf -- "$catalog_home"' EXIT
omp=$(realpath "$1")
test "$("$omp" --version)" = "omp/$version"
# A synthetic login exposes the bundled Codex catalog without discovery or user overrides.
(
  cd "$catalog_home"
  env -i HOME="$catalog_home" PATH="$PATH" OMP_SKIP_SETUP=1 OPENAI_CODEX_OAUTH_TOKEN=fixture \
    "$omp" models openai-codex --json --no-extensions --kind all |
    jq -er '.models[] | select(.selector == "openai-codex/gpt-6.3-astra") | .selector'
)
echo "Verified OMP $version"
export STRM_PINNED_OMP="$omp" STRM_PINNED_OMP_VERSION="$version" STRM_BOARD_REQUIRE_HOST_SCENARIOS=1
unset STRM_BOARD_SANDBOX
cargo test --locked --offline --test cli -- --include-ignored --nocapture launch::setup_provider_matrix pinned_omp_
