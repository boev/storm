#!/usr/bin/env bash
# Install or update STRM AI from a verified Linux release archive.
#   curl -fsSL https://raw.githubusercontent.com/boev/storm/main/get.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/boev/storm/main/get.sh | bash -s -- --system-deps
set -euo pipefail
umask 077

work=
fail() {
  printf 'STRM: %s\n' "$1" >&2
  exit 1
}
cleanup() {
  if [[ -n $work ]]; then rm -rf -- "$work"; fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

protocol() {
  [[ $1 != *\?* && $1 != *\#* && $1 != *[[:space:]]* ]] || return 1
  local authority
  case $1 in
    https://*)
      authority=${1#https://}
      authority=${authority%%/*}
      [[ $authority =~ ^([A-Za-z0-9.-]+|\[[0-9A-Fa-f:.]+\])(:[0-9]+)?$ ]] || return 1
      printf '=https\n'
      ;;
    http://*)
      authority=${1#http://}
      authority=${authority%%/*}
      [[ $authority =~ ^(\[::1\]|127\.0\.0\.1|localhost)(:[0-9]+)?$ ]] || return 1
      printf '=http\n'
      ;;
    *) return 1 ;;
  esac
}

fetch() {
  local url=$1 output=$2 limit=$3 proto
  proto=$(protocol "$url") || fail "refusing unsafe release URL"
  if [[ $proto == '=http' ]]; then
    curl --disable --fail --silent --proto "$proto" --connect-timeout 15 --max-time 600 \
      --max-filesize "$limit" --output "$output" "$url" 2>/dev/null || fail "release download failed"
  else
    curl --disable --fail --silent --location --proto "$proto" --proto-redir =https --tlsv1.2 \
      --connect-timeout 15 --max-time 600 --max-filesize "$limit" --output "$output" "$url" \
      2>/dev/null || fail "release download failed"
  fi
}

latest_tag() {
  local root=$1 proto location prefix
  proto=$(protocol "$root") || fail "refusing unsafe release URL"
  location=$(curl --disable --fail --silent --proto "$proto" --proto-redir =https --tlsv1.2 \
    --connect-timeout 15 --max-time 30 --output /dev/null --write-out '%{redirect_url}' \
    "$root/releases/latest" 2>/dev/null) || fail "could not resolve the latest release"
  prefix="$root/releases/tag/"
  [[ $location == "$prefix"* ]] || fail "unexpected latest release redirect"
  printf '%s\n' "${location#"$prefix"}"
}

main() {
  local root=${STRM_RELEASES_URL:-https://github.com/boev/storm} tag version arch archive download
  local expected= actual line digest file count=0 extracted=0
  local arg
  local -a forwarded=()
  root=${root%/}
  for arg in curl tar sha256sum mktemp uname; do
    command -v "$arg" >/dev/null 2>&1 || fail "$arg is required"
  done
  for arg in "$@"; do
    case $arg in
      --yes|--no-setup|--system-deps) forwarded+=("$arg") ;;
      *) fail "unsupported installer option: $arg" ;;
    esac
  done
  protocol "$root" >/dev/null || fail "refusing unsafe release URL"
  case $(uname -s) in
    Linux) ;;
    *) fail "STRM AI release archives are available for Linux only" ;;
  esac
  case $(uname -m) in
    x86_64|amd64) arch=x86_64 ;;
    aarch64|arm64) arch=aarch64 ;;
    *) fail "unsupported Linux architecture: $(uname -m)" ;;
  esac
  if [[ -n ${STRM_VERSION:-} ]]; then
    version=$STRM_VERSION
  else
    tag=$(latest_tag "$root")
    [[ $tag == v* ]] || fail "unexpected release tag: ${tag:-none}"
    version=${tag#v}
  fi
  [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]] \
    || fail "invalid STRM_VERSION: $version"
  tag=v$version
  archive="strm-ai-$version-linux-$arch-musl.tar.gz"
  download="$root/releases/download/$tag"
  work=$(mktemp -d "${TMPDIR:-/tmp}/strm-get.XXXXXX") || fail "cannot create a private temporary directory"
  fetch "$download/SHA256SUMS" "$work/SHA256SUMS" 65536
  fetch "$download/$archive" "$work/$archive" 67108864

  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line =~ ^([0-9a-f]{64})[[:space:]]+\*?([^[:space:]]+)$ ]]; then
      digest=${BASH_REMATCH[1]}
      file=${BASH_REMATCH[2]}
      if [[ $file == "$archive" ]]; then
        ((count += 1))
        expected=$digest
      fi
    fi
  done < "$work/SHA256SUMS"
  [[ $count == 1 ]] || fail "SHA256SUMS must contain exactly one entry for $archive"
  actual=$(sha256sum -- "$work/$archive") || fail "cannot hash $archive"
  [[ ${actual%% *} == "$expected" ]] || fail "$archive does not match its SHA-256; nothing installed"

  tar -tzf "$work/$archive" > "$work/members" || fail "cannot list $archive"
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line == bin/strm ]]; then ((extracted += 1)); fi
  done < "$work/members"
  [[ $extracted == 1 ]] || fail "$archive must contain exactly one bin/strm"
  (ulimit -f 65536; tar -xOzf "$work/$archive" -- bin/strm > "$work/strm") \
    || fail "cannot extract bin/strm from $archive"
  [[ -s $work/strm ]] || fail "release binary is empty"
  chmod 700 "$work/strm"
  "$work/strm" __install-archive "$version" "$expected" "$work/$archive" "${forwarded[@]}"
}

main "$@"
