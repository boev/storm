# Extension packs

Use `strm pack add board` to enable the built-in board pack, or `strm pack add ./folder` to review and activate a local pack. `--yes` skips confirmation, not validation. `strm pack list` shows active and inactive packs. `strm pack remove NAME` deactivates the pack and removes its saved copy without editing the source. `board` is reserved: removing it deactivates the built-in skill and leaves any owner contract and rule files untouched.

A local pack declares its skills in `pack.yml`. Native STRM does not install pack tools or run pack hooks, commands, or jobs.

The board pack supplies the card rule and lane contract. An installed board contract can select a different card rule; both `strm board lint <n>` and pickup use that rule. `strm board verify` checks the private Project, team membership and Status mapping without changing GitHub. See [Board setup](board/AGENT-SETUP.md) to connect a Project without enabling pickup.
