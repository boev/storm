#!/bin/sh
set -eu
umask 077
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
INSTALL_DIR=${STRM_INSTALL_DIR:-"$HOME/.local/bin"}
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"${TMPDIR:-/tmp}/strm-target"}
export CARGO_TARGET_DIR

DEV_BUILD=0
case "${1:-}" in
  --dev) DEV_BUILD=1; shift ;;
esac
if [ "$#" -ne 0 ]; then
    printf '%s\n' 'Usage: ./install.sh [--dev] (verified releases: get.sh)' >&2
    exit 2
fi
if [ -L "$INSTALL_DIR/strm" ]; then
    printf '%s\n' 'Refusing to replace an installed launcher; set STRM_INSTALL_DIR to a separate directory for a dev build.' >&2
    exit 1
fi
if ! command -v ld >/dev/null 2>&1 && command -v clang >/dev/null 2>&1 && command -v ld.lld >/dev/null 2>&1; then
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER:-clang}
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER
    case "${RUSTFLAGS:-}" in
        *"-fuse-ld=lld"*) ;;
        *) RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C link-arg=-fuse-ld=lld"; export RUSTFLAGS ;;
    esac
fi

status=$(GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
    git -C "$SCRIPT_DIR/.." status --porcelain=v1 --untracked-files=normal -- .)
if [ -z "$status" ]; then
    bash "$SCRIPT_DIR/build-version.sh" check
elif [ "$DEV_BUILD" -ne 1 ]; then
    echo 'Numbered builds require a clean checkout.' >&2
    exit 1
fi

if [ "$DEV_BUILD" -eq 1 ]; then
    STRM_DEV_DIRTY=0
    if [ -n "$status" ]; then STRM_DEV_DIRTY=1; fi
    export STRM_DEV_DIRTY
    STRM_DEV_BUILD=1 cargo build --locked --offline --release --manifest-path "$SCRIPT_DIR/Cargo.toml"
else
    cargo build --locked --offline --release --manifest-path "$SCRIPT_DIR/Cargo.toml"
fi
mkdir -p "$INSTALL_DIR"
temp=$(mktemp "$INSTALL_DIR/.strm-dev.XXXXXX")
trap 'rm -f -- "$temp"' EXIT HUP INT TERM
install -m 755 "$CARGO_TARGET_DIR/release/strm" "$temp"
mv -fT -- "$temp" "$INSTALL_DIR/strm"
printf 'Installed dev build at %s\n' "$INSTALL_DIR/strm"
