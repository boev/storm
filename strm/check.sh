#!/bin/sh
set -eu
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$SCRIPT_DIR"
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"${TMPDIR:-/tmp}/strm-target"}
export CARGO_TARGET_DIR

if ! command -v ld >/dev/null 2>&1 && command -v clang >/dev/null 2>&1 && command -v ld.lld >/dev/null 2>&1; then
    if [ -z "${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER:-}" ]; then
        CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=clang
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER
    fi
    case " ${RUSTFLAGS:-} " in
        *"-fuse-ld=lld"*) ;;
        *) RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C link-arg=-fuse-ld=lld"; export RUSTFLAGS ;;
    esac
fi

# Check the final rebased commit, not a work-in-progress or an exported source tree.
if status=$(git -C .. status --porcelain --untracked-files=normal -- . 2>/dev/null) && [ -z "$status" ]; then
    bash "$SCRIPT_DIR/build-version.sh" check
fi
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
unset STRM_BIN
if [ "${STRM_BOARD_SANDBOX:-}" = 1 ]; then
    printf '%s\n' 'SKIP in board sandbox (host/CI only): cold-cache Cargo, pinned-source update, board worker landing, and skill mount-refusal scenarios'
fi
cargo test --locked --offline
