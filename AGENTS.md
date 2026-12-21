# STRM AI — product rules

These rules apply when you change STRM itself. The workspace contract that STRM gives to users is a separate file, `controller/templates/AGENTS.md`.

## Less is more

- **Command budget.** The user-facing CLI has about 30 commands, subcommands included. A new command or subcommand needs a user need written in the brief. Extending an existing command, or adding nothing, comes first.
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
