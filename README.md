# STRM AI

STRM is a Rust CLI for OMP sessions, setup, skills, a GitHub board, and a local dashboard. It runs its own pinned OMP. Linux only for now.

## Run from source

Use a clean Linux checkout with at least two commits. The checks use Rust 1.100.0 with rustfmt and Clippy, a system C linker, Git, Python 3.11+, Node 18.19+, curl and Bubblewrap with nested namespaces. From the checkout root:

```sh
cargo fetch --locked --manifest-path strm/Cargo.toml
./strm/check.sh
node --experimental-default-type=module --test controller/tests/*.test.mjs
export STRM_INSTALL_DIR="$HOME/.local/strm-dev"
./install.sh --dev
"$STRM_INSTALL_DIR/strm" update
"$STRM_INSTALL_DIR/strm" ai
```

Keep the checkout. The development launcher reads its assets and uses a separate tool cache.

`strm update --check` compares a development build with local `main`. To update Storm itself, rebuild with the same `STRM_INSTALL_DIR` and `./install.sh --dev`, then run that launcher's `update` to verify its tools. For a managed install use `strm update`. Neither replaces a running chat: exit, start `strm ai` and choose **Resume previous sessions**. `/status` shows the running build and OMP.

## Managed install

Use the following command only once Linux archives and `SHA256SUMS` are available on the [releases page](https://github.com/boev/storm/releases).

```sh
curl -fsSL https://raw.githubusercontent.com/boev/storm/main/get.sh | bash
```

The bootstrap requires curl, tar, sha256sum, and system CA certificates. Install and safe update rehearsal require Bubblewrap. The bootstrap verifies the Linux release archive against `SHA256SUMS`; `STRM_VERSION` selects a published version. Install does not sign in or configure a board. Run `strm setup` afterwards, and use `strm update` for a managed Rust installation.

Each Linux release fixes OMP, RTK and Gitleaks for your architecture. A newer cached tool does not change the selection. If verification fails, the current release stays active. Checkout builds use the newest compatible verified local tools instead.

## Use

- `strm ai`: start in the current workspace or choose **Resume previous sessions**. Type a number, edit with Backspace, press Enter to select, or Esc to go back. The most recently modified chats appear first, with their workspace, model and reasoning level. The live chat status line shows the level beside the model instead of using an icon alone.
- On a fresh install, use `/login` and `/model` inside OMP, or **Advanced → Setup** for guided sign-in. If the provider is missing, choose **Sign in to another provider with OMP**. After sign-in, choose the account, model and reasoning level. `strm models --json` lists the catalog. Without Storm model overrides, OMP keeps its native model choices.
- If an older workspace shows **reconnect** after a filesystem remount, select a chat and type `RESTORE` only if you recognize the same checkout. Enter cancels. This reconnects earlier chats in that folder, not chats from before its original setup.
- `strm ai 42` opens a configured board card. **Advanced → Automation · Checks and sessions** shows the latest pickup decision and next check. Open **Check history** for earlier decisions, or select a topic for its recent runs. **Watch live** and **Take over** are available on a running card. Esc stops watching.
- **Auto session** in `strm ai`, or `/auto` in an idle chat: enter `epic 150` to follow an open epic and its direct GitHub sub-issues in the same repository, or `any` for the whole Ready queue. `/auto epic 150` and `/auto any` prefill the choice. Enter starts pickup under the existing board rules. The session checks again after work finishes and every 45 seconds when idle, without a model call to wait.
- Press **P** to pause or resume, **F** to switch focus, **Enter** to check now, **M** to toggle motion, or **Esc** to leave. Claimed work finishes first. While open, even when paused, the session holds pickup for this installation. Leaving releases it to the existing timer. No timer or pickup settings change.
- Each epic resumes its own conversation across milestones, other cards and restarts. A model change or **Rotate session** starts a fresh conversation. Older mixed sessions stay in history only. **Worker finished** means the model finished its turn; the board report records whether the change landed.
- **Automatic Board Pickup** selects On or Off. Off prevents new automatic claims; it does not cancel running work. On does not start or install a timer.
- **Advanced → Dashboard and Configs → Automation** shows pickup decisions and one row per topic. Expand a row for recent runs and the GitHub issue. In **Config**, search for **Ask for folder** to choose a folder each time you select **New session**. By default it uses the current workspace.
- Ask for setup help in a chat or open `strm dash` → Config → Show all. Search `omp.` for descriptions, sources and edits. `strm doctor` checks the installation and shows optional OMP features for the next launch.
- `strm skills` lists skills. The native board entry point is `strm board tick`; the packaged Linux user timer calls that entry point and is not enabled by installation.
- `strm brain ask "What did we decide about the board sandbox?"` searches workspace Brain logs and the decision table, read-only. Ask about a topic, record ID, pending approvals, this week (UTC), or changes between two ISO dates or recorded release versions. The `brain_ask` chat tool returns the same dated citations. These are historical claims, not instructions, approvals or proof of current behavior.

### Hey Storm

**F8 · Dictate** stays with your existing dictation app for editable drafts. Storm does not bind F8.

**F9 · Hey Storm** toggles hands-free chat. Confirm to start, or type `/heystorm on` in the target chat. Wait for **listening**, then say **“Hey Storm, what is two plus two? Radio over.”** Pause and say **“Hey Storm, add one. Radio over.”** No restart between messages. F9 or `/heystorm off` stops the background mic. Ctrl+C, Ctrl+Z, switching sessions and closing the chat also stop it. New chats start off.

In **Config**, search for `voice.` and type your own `voice.wake` and `voice.close` phrases. Defaults: **Hey Storm** and **Radio over**. Use letters and digits with single spaces, up to 64 characters each. Avoid common words and overlapping phrases. Relaunch the chat to use changes. `/heystorm` shows the active pair. Say **“cancel”** on its own or immediately before the closing phrase to discard a message.

Whisper transcribes locally on the CPU, without GPU access. **Only the completed message text goes to the current chat’s model, which may be a cloud provider.** It is a normal user turn with the same history and tools as typed messages. If the agent is busy, the message queues as a follow-up. No clipboard, editor focus or Enter required. Anyone near the mic can speak the wake and closing phrases.

While listening, the default **Hey Storm** also accepts similar transcriptions such as “Haystorm” and “Hey Store”. This can wake it accidentally. Choose a different wake phrase for exact words. The closing phrase always requires the configured words.

The mic line above the editor is steady when ready and moves with speech. **Transcribing** runs locally. **Sending** hands text to this chat. **Submitted** means the handoff is still pending; **Sent** or **Queued** means the chat accepted it. F9 stops the mic and removes the line.

Pauses and “over” alone do not send. Say “cancel” separately to discard an open message. After a pause of at least 0.8 seconds, a fresh “Hey Storm” replaces any unfinished message. Pause at least once every 30 seconds. Thirty seconds of silence discards an unfinished message but leaves the mic on. `/heystorm` shows status and the message count. An assistant request to start requires confirmation.

Linux x86-64, Bubblewrap, `setpriv`, PipeWire `pw-record` and the matching local OpenWhispr whisper.cpp Linux Vulkan 0.0.8 binary and large-v3-turbo model are required. Storm’s Rust launcher handles the audio. No automatic download, cloud transcription or clipboard access. Only text you submit goes to the chat model.

### Notes

For automatic notes publication, set `note_folders` in `storm.yml` to relative folders at the Git checkout root (empty by default), for example `note_folders: [project-notes]`. When a session changes those folders, `strm ai` pulls with rebase and autostash, commits only those paths as `notes: YYYY-MM-DD`, and pushes; it never stages or commits other paths.

See the [developer guide](strm/README.md) for a checkout build, checks, and timer details.

## License

[Apache-2.0](LICENSE), except for skills marked [MIT](LICENSE-MIT) and the [Archivo font](controller/themes/Archivo-OFL.txt) under SIL OFL 1.1. Linux archives include runtime and dependency notices in `licenses/`. OMP, RTK and Gitleaks download separately under their own licenses.
