# Contributing to Storm

These instructions apply to this repository. For the default instructions in a new workspace, see [the workspace template](controller/templates/AGENTS.md). Use synthetic accounts, paths and examples in documentation, tests and screenshots.

## Product conventions

- Prefer an existing command or setting. Add a command only for a distinct user need.
- **One home per feature.** Each feature lives in exactly one primary place:
  - CLI: frequent human actions and scripting
  - Agent tool: anything an agent does during a chat
  - Dashboard: browsing, status and occasional settings
  Do not mirror a feature across all three "for completeness".
- **Automatic beats a command.** If a step always follows another (migration, workspace init, lint before save), run it automatically instead of adding a command.
- **Internal stays hidden.** Helper subcommands (job exec, MCP serve and the like) never appear in `--help`, the dashboard or the docs.

## User experience

- `strm ai` works from any folder without setup questions. It never writes STRM files into a user's project.
- The dashboard is curated by hand. Never auto-list registries, parsers or config keys onto a page.
- Show what changed from the default; put the rest behind "Show all". Round numbers. No raw JSON in the UI.
- Prefer a table, chart or status badge to prose.

## Engineering

- **One source of truth.** All Storm preferences live in the user’s `storm.yml`; visual tokens live in `controller/themes/`. At startup, reconcile every consumer from those sources through the existing launch overlay under Storm state. Generated files, OMP configuration and workspace copies are not independent Storm settings. Import legacy inputs once; never copy generated values back. Credentials, operational state and locked product policy are not preferences.
- Follow the [trunk-based-dev skill](controller/catalog/skills/trunk-based-dev/SKILL.md) for checked landings on `main`.
- One patch per different numbered build on `main`. Run `bash strm/build-version.sh next` and include the three version files in the final commit of the card. Recheck after rebasing. Rebuilding the same commit keeps its number. On revert keep the current version files and advance from there, never restore an old number. Install only clean numbered builds, never a dirty test binary.
- Removing a command needs a migration note in the changelog and, for one release, a short message pointing to its replacement.
- Run `./strm/check.sh` for the Rust fmt, Clippy, and acceptance gates. Check the real Linux surface in a disposable HOME; do not activate an installed release or enable pickup to exercise a change.
- Try a development build with `STRM_INSTALL_DIR` set to a separate directory and `./install.sh --dev`, then run that `strm`.

## Linux release

Follow the [release guard](strm/release-guard/SKILL.md) and [runbook](strm/README.md#linux-release). Use a separate clean checkout. Require the approved GitHub repository, the checkout origin and the repository in `strm/Cargo.toml` to match. Limit GitHub access to that repository. Freeze the reviewed commit, locks, workflow, installer, package script and toolchain. Never log credentials. **Stage mutates GitHub:** only with explicit stage approval run `gh workflow run release.yml --ref main -f source_sha="$sha"` after verifying the exact tip. Verify the run SHA, build, inventory, scans and checksums, then STOP. No automatic publication.

Ship only after independent review and separate human approval of the exact source, run and asset digests. Any change voids approval. Use `gh release create --draft` and verify the target and draft assets before `gh release edit --draft=false --latest`. This distributes files only; review that no hosted data, writers or schema are touched before marking maintenance, snapshots and migrations inapplicable. Stop on any unknown state or failed check. Verify public downloads and a fresh install immediately after promotion, before switching launchers. Keep status `resumed` until a human confirms setup and resume, or explicitly approves a separately reviewed `closed_unattested`.
