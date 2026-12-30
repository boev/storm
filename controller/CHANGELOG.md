# Storm AI changelog

## Unreleased
- **Dashboard.** `strm dash` opens in your browser and signs in by itself. Without a browser, or over SSH, it prints a link that works once. If the dashboard is already running, `strm dash` opens that one with a new link. If another program uses the port, Storm takes the next free one.
- **Local AI.** Monitor configured loopback model servers, live token rates and local hardware in the dashboard. Reads llama.cpp, Basalt and Caldera servers. Optional router model IDs are inspected without loading or waking models that are not loaded. Configure up to eight servers under `local_ai` in `storm.yml`.
- **Subscription AI.** View signed-in provider status, plans, usage windows and model roles. Choose Chats and connected Board models separately; Board choices follow its model rules, and changes preserve the other role. Configured local models are available for Chats. Config groups Subscription AI, Local AI and All settings. `#usage` opens Subscription AI.
- Releases before this one refuse local AI settings or a local main model; remove `local_ai` and select a subscription main model before going back.
- **Skills servers.** Connect a skills server with `strm skills connect URL`, browse `strm skills available`, and stage a listed skill with `strm skills add NAME`. Disconnecting removes the connection but keeps saved skills.

- **Send by voice.** While dictating, a phrase of your choice sends the message: `strm config set dictation.end "over and out submit"`. With `dictation.start`, for example `"Hey Storm"`, what you said before it is left out. Both phrases only have to sound right: "Haystorm" or "Here Storm" also start a message, and commas do not matter. If no start phrase was heard, all you said is sent. Config lists the voice settings under **Voice**. Both are off by default, and a phrase in typed or pasted text sends nothing. Releases before this one refuse a profile with these settings: run `strm config unset dictation` before going back.
- **OMP 19.8.14.** Tool calls that a model writes as plain text no longer run by default, because a file or web page can trick a model into writing one. A message you send while the agent works now gets its own answer beside the run; press Enter twice quickly to send it straight to the agent.
- **Fewer tools in every chat.** Removed `config_explain`, `config_set` and `config_unset`, which stopped working when `strm config KEY` was removed. Ask the assistant to change a setting as before: it uses the `strm-setup` skill and asks before it applies anything.
- **Shorter board guide.** `strm-playbook` now covers connecting a board and a first card. The `board` skill, added with a connected board, holds the rules for cards, lanes and retries.
- **Model groups:** the optional Claude 5.6 setup group uses Opus for review and advice and Sonnet for research. Reviewers bypass RTK. `strm models` marks unverified local candidates. The old `free_models` switch no longer adds providers: select providers explicitly.
- **Doctor** recognizes intact themes from older installations instead of reporting them as damaged.

- **Boards** now use reviewer and owner roles for questions. After two failed runs, only the repository owner listed on the team can approve a retry. Post `Approve retry` as the entire first line of a new comment. A trusted team member must then reapply Ready. Previous approval wording no longer unlocks a retry.
- **Two machines, one board:** a check no longer blocks a card that is still running on another computer. If that computer is gone for good, move the card out of Running yourself. Update every machine that runs pickup.
- `strm board status` shows the last automatic pick, the next check and every Ready, Running, Review or Blocked card, with the reason a card is blocked.
- **Board runs switch provider.** When the lead model's provider reaches its limit or refuses the sign-in, the run continues on your next model from another provider. If none can work, the card stays Ready without a failed attempt and pickup waits longer between tries.
- **Editing a card while it runs** sends it back to Ready for a run with the new text. It no longer counts as a failed run.
- Closing a running card no longer holds up the queue.
- Board commands may run for 10 minutes, or up to an hour when the agent asks. A command that takes too long no longer blocks the whole card.
- Finished epic tasks fold their details, so long stories stay readable.
- **Automatic notes** no longer push conflict markers, leave a checkout in the middle of a rebase, or publish your other unpushed commits. When notes can’t be pushed safely they stay committed locally. Repositories without every configured folder now work.
- `strm --help` no longer lists `access` and `jobs`, which had no working command.
- **Workspace guidance** asks agents to follow the project’s own checks, review process and permissions.

- **Only what you name is used.** Choosing Claude, OpenAI or custom providers now blocks every other provider OMP knows. OMP no longer contacts open model catalogs at startup, and helper jobs use your `smol` or `default` model when one is set. `providers: custom` allows only the providers named under `models`.
- **Web access** has two settings. `web.search` is your provider's own search, `off` or a list of engines. `web.sites` limits the websites agent tools may open.
- Web search works again when `providers` is `claude`, `openai` or `both`.
- **OMP sharing, live streaming, tool reports, telemetry and public image uploads are locked off.** `/share` and `/collab` are disabled.
- **Skills** made for other tools (`.claude/skills`, `.agents/skills`) no longer load by themselves.
- `strm models` and setup list chat models only, without free, local or helper models.
- **Dictation** replaces Storm Voice, F8 drafts and Hey Storm. Turn on `omp.stt.enabled` and hold Space. Speech is transcribed on this computer. Old `voice` settings are ignored, and so are saved values that conflict with a new lock. You can delete `~/.local/share/storm/voice`.

- **Humanless** can investigate alternatives and repeat checks while making progress. It still respects permissions and limits.
- **Skills** now include two guides: `strm-setup` for everyday use and configuration, and `strm-playbook` for boards. The `trunk-based-dev` workflow remains available for landing cards. Update cards that name retired helper skills before running them.

- **Dashboard** now runs at `http://localhost:7876/`. Use `--port` to choose another port.

- **Auto session** follows one epic or the whole Ready queue from `strm ai` or `/auto` in a chat. Watch decisions, progress and the countdown in place. Press **M** for a still display.

- **Advanced → 2** and dashboard **Automation** show when pickup ran, which card it claimed and why, or why it picked nothing. Open **Check history** for earlier decisions.
- Auto sessions are grouped by topic. Each epic keeps its own conversation between milestones, even after switching epics or restarting. Select a running topic to watch or take over. Older mixed conversations are history only.
- **Automatic Board Pickup** shows On or Off. The dashboard links each known topic to its GitHub issue.
- **Dashboard and Configs** has compact rows, switches, choice lists and inline editing. **Other folder** moved to Config → **Ask for folder on New session**.

- **Adding a skill** now shows a short checklist. Press `d` for details. Enter saves only when checks pass without warnings. With warnings, Enter rejects and `--yes` cannot override.
- Development builds now check against local `main` at startup and with `strm update --check`, without downloading or installing anything.
- Development startup and `update --check` flag OMP versions that differ from the tested pin. Run `update` on the dev launcher to install verified tools without switching Storm releases.
- Startup, saved chats and the live chat status line show the reasoning level beside the model. Choose with Enter, correct with Backspace. **Resume previous sessions** loads history on demand and shows workspace, age and saved model, including changes made in OMP.
- Reconnect older chats after a device renumbering by confirming the same checkout at the terminal. Chats started in the home folder can now be resumed too.
- Fresh setups can use OMP’s `/login` and `/model` without first assigning Storm model roles.
- Linux releases now pin OMP, RTK and Gitleaks per architecture instead of choosing versions during installation.
- `/status` distinguishes the running chat from a replaced launcher. Exit and resume to pick up a new build.
- Starting with **2.0.1**, each new numbered build advances the last number. Compare `strm --version` with `/status` in an open chat.
- Older Git-source installations need one update from the new checkout. From the checkout root, run `cargo run --locked --offline --manifest-path strm/Cargo.toml --bin strm -- update`.
- Saving model settings rebuilds the OMP overlay immediately. Doctor distinguishes a stale overlay from a damaged file.
- Specialist model pins take priority over the lead in chat and on cards. Chat reports when a specialist falls back to another model.
- Ask about recorded decisions, replacements and changes with `strm brain ask "question"` or the `brain_ask` chat tool.
- Browse manual and auto session timelines, open recent steps read-only and copy the terminal command to continue.
- See installed skills, their sources, load folders and declared versions in the dashboard.
- Inspect role models, effort and provider sign-in in Agents, including overrides from a board card.
- Search Config by key or meaning. Preview the exact terminal command before saving a user or workspace setting.
- See the percentages used and left beside each subscription reset in Overview and Usage. Check board settings in Overview and check for updates without installing them with `strm update --check`.
- Switch between dark and light with the sun or moon in the sidebar. Both modes use blue. On phones, open Menu to reach the switch.
- See optional OMP features in Doctor and Config. Archive lookup, automatic lesson capture and spoken replies now default off in Storm. Existing `storm.yml` choices win.
- The Rust binary is now `strm`. The legacy Python updater cannot switch automatically: preserve your Python launcher and profile before installing the verified native release. The Rust board timer is not enabled by installation.
- The previous `strm config export/import`, `strm mcp`, `strm access` and Brain editing commands are not part of the native executable. Back up `storm.yml` directly; OMP owns its optional MCP bindings. Existing Brain data and credentials are left untouched.

- Start `strm ai` from anywhere: pick up a recent chat or start in a saved project. Setup no longer asks for a work folder.
- Storm uses its pinned OMP without installing an `omp` command. If you use `omp` separately, keep your own installation.
- In ask mode, see update notes after accepting; declining goes straight to the chooser. Startup shows the wordmark once.
- Storm ships a shorter working agreement. Normal asks only for decisions that need you; Humanless records blocked actions and keeps working.
- Larger work follows the configured review policy, which requires two distinct review focuses and does not require separate provider families.
- Set up Storm on Linux with guided AI sign-in. `strm setup --yes` initializes local defaults only. Review and apply a separate plan to join or create a private GitHub Project. Pickup stays paused, and undo restores only local settings.
- Review, add, list and remove extension packs through `strm pack`. Pack scripts and tool installation are not supported. Board lint and pickup now use the same owner-selected card rule.
- Board pickup uses the coding template and bundled skills from the Rust build, even if a Python installation is still on disk.
- Before starting a Rust board run, STRM fetches the checkout’s locked crates into its dedicated cache. The worker and acceptance checks use that cache read-only and offline.
- Watch a running card or take over without granting extra tools. Idle board ticks do not start a model.
- `strm board tick` names the process holding the pickup lock outside the timer. If a hand session has held it for more than 30 minutes, the tick suggests closing that session to release it.
- Open the Dashboard or Setup from `strm ai` → Advanced, or pause automated board pickup without leaving the menu.
- See the full STRM AI wordmark in a colored chat terminal at least 80 columns wide, or a one-line header otherwise.
- Choose a GitHub release, a GitHub branch or a clean local checkout as the update source. GitHub updates use your signed-in account.
- Update from a STRM AI folder inside a monorepo. The build shows the monorepo commit.
- Changing update sources requires confirmation, and Storm only offers a cross-source build when Git history proves it is newer. If a candidate cannot read your settings, Storm keeps the current build.
- Invalid optional settings no longer stop chats from opening. Storm warns and turns off the affected feature until you fix its settings.
- See installed versions and the configured model at interactive start. Automatic updates show the old and new commit.
- OMP keeps its native to-do colors in Storm chats, and the task progress bar is blue again.
- Storm keeps setup choices and workspace overrides in `storm.yml`. Plain OMP still uses its own settings.
- See at a glance whether the chat is working, idle or waiting for your approval. The status row uses theme colors and symbols and puts the view last.
- Use `/strm` or `/status` in chat to check for updates, refresh skill and agent status, and see what Storm synced without restarting.
- Find Storm, OMP, and project paths in `strm doctor` and the dashboard’s Files page. Chat startup shows the selected project.

## 0.9.0

- Start or resume Storm chats from any project without initializing it. The chooser shows recent sessions across folders and marks those in the current folder.
- See each effective setting once, with its source, and costs rounded to cents. Choose model providers and the optional advisor in Setup or Settings without changing plain OMP; move old workspace advisor overrides and `omp.enabledModels` filters to those controls.
- Find 29 public commands in `strm --help`. Use `strm --version`, bare groups, `strm config KEY` and `config export` or `import`; removed commands explain their replacements and exit 2. See the controller guide for the optional pre-commit scan in seeded workspaces.
- Open the dashboard for a one-screen Home and linkable pages. Press Ctrl+K to find a page or setting; Settings shows changes first, and Usage charts spend by day, model and recorded role.
- Use `./install.sh --dev` to activate a checkout without rerunning Setup. New chats show the version, contract hash, agent and skill counts; release notes or dev commit subjects appear once per version.

## 0.8.0

- Use `strm config` to inspect and change layered Storm settings.
- Open the local dashboard for settings, sessions, usage, jobs, and approvals.
- Use the bundled skills or save your own without copying them into each project.
