# STRM development

From the checkout root, set `STRM_INSTALL_DIR` to a separate directory and run `./install.sh --dev`. That builds the Rust `strm` from the checkout without updating or switching an installed managed launcher. `./strm/check.sh` runs Rust formatting, offline Clippy, and the offline tests. CLI acceptance runs in disposable homes. Config CLI writes are developer tools; users use AI setup or the dashboard for preferences.

Before committing a new numbered build, run `bash strm/build-version.sh next` from the checkout root. Commit the patch number in `strm/Cargo.toml`, `strm/Cargo.lock` and `controller/lock.json` with the change. Clean development builds and release packages check the increment against the first parent (Git depth ≥ 2). Rebuilding that commit keeps its number. Dirty builds are for isolated testing only.

Development builds compare the installed Storm source with local `main` at interactive startup and on `strm update --check`. This does not fetch or install anything. `update.on_start: off` skips the startup check. Only a clean build with matching checkout files gets the checkmark.

Run the development binary’s `update` command to fetch and verify the Linux tools pinned at build time. For example, `STRM_INSTALL_DIR="$HOME/.local/strm-dev" ./install.sh --dev`, then `"$HOME/.local/strm-dev/strm" update`. This leaves the managed launcher alone. An open circle beside OMP shows a difference from the tested version. Newer verified development engines stay selected. Rebuild to change Storm itself or pick up new pins.

The push workflow runs real-CLI scenarios. To run just the whole flows from this directory: `cargo test --locked --offline --test cli whole_flow_`. The fixtures need Linux with Bubblewrap (including nested namespaces), system Cargo and Rust, Git, Python 3, Node 18.19+ and curl. Fetch the locked Cargo dependencies before running offline. No account or running timer is required.

Managed native releases can offer updates at the interactive start menu. Enter keeps the current release; headless and development launches do not activate startup updates. Releases carry the Linux systemd user unit templates under `strm/systemd/`; the timer service runs `~/.local/bin/strm board tick` and uses STRM's private tmux server. Installing a release does not install, start, or enable the timer. Remove or disable the old Python job before any timer handoff; leave `board.paused` set until explicitly ready to run the new timer.

Rust board pickup needs system Cargo, Python 3.11+ and access to crates.io before the worker starts. The worker and required checks remain offline.
For this repository, configure the board to run `strm/check.sh` offline, including its linker setup. The script must match the executable on the workflow target. The agent's sandbox still skips four host-dependent scenarios: cold-cache Cargo, pinned-source update, board worker landing, and skill mount refusal. Before publishing, the host worker runs the check against the retained candidate in a separate offline environment. All four scenarios are required there. A failed check or unavailable namespace leaves the candidate on the card branch instead of landing it.

`strm skills add SOURCE` checks a folder, ZIP, or public GitHub folder URL. Press `d` for the file list and skill instructions. With no warnings, Enter or `y` saves; `n` rejects. With warnings, Enter rejects. Only the exact override phrase shown in the terminal can save a flagged package. `--yes` works only without warnings. Invalid packages and detected secrets are blocked. These checks look for specific patterns, not proof of authorship or safety.

`strm skills remove NAME` removes a saved skill or collection. OMP reads optional bindings from its separate user `mcp.json`; `strm ai` does not use a workspace MCP file.
