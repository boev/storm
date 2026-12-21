<p align="center">
  <img src=".github/strm.svg" width="100%" alt="STRM AI">
</p>

<p align="center">
  <strong>AI coding sessions in your terminal.</strong><br>
  Resume a chat, review a skill, or work through a GitHub board with a team of agents.
</p>

<p align="center">
  <a href="https://github.com/boev/storm/actions/workflows/install-lifecycle.yml?query=branch%3Amain+event%3Apush"><img src="https://github.com/boev/storm/actions/workflows/install-lifecycle.yml/badge.svg?branch=main&amp;event=push" alt="Rust checks on main"></a>
  <a href="https://github.com/boev/storm/releases/latest"><img src="https://img.shields.io/github/v/release/boev/storm?label=release&amp;color=7957d5" alt="Latest release"></a>
</p>

<p align="center">
  <a href="#managed-install">Install</a> ·
  <a href="#first-chat">First chat</a> ·
  <a href="#everyday-commands">Commands</a> ·
  <a href="#uninstall">Uninstall</a>
</p>

## Managed install

STRM AI runs [Oh My Pi](https://github.com/can1357/oh-my-pi) (OMP) on **64-bit Linux**. No Rust toolchain needed.

| System | Where to run the installer |
| :--- | :--- |
| **Linux** | Native on x86-64 and ARM64. |
| **Raspberry Pi** | Raspberry Pi OS Lite (64-bit), locally or over SSH. |
| **macOS** | Linux VM: ARM64 on Apple silicon, x86-64 on Intel. |
| **Windows** | Linux shell in [WSL 2](https://learn.microsoft.com/windows/wsl/install) or a Linux VM. |

<details>
<summary><strong>Raspberry Pi</strong> · Check your OS first</summary>

For a fresh SD card, select **Raspberry Pi OS Lite (64-bit)** in [Raspberry Pi Imager](https://github.com/raspberrypi/rpi-imager/releases/latest). Boot the Pi, open a terminal and check:

```sh
uname -m
getconf LONG_BIT
```

Look for **`aarch64` and `64`**. A 64-bit kernel can still run a 32-bit OS. If you see `armv7l` or `32`, use a 64-bit OS on a compatible Pi. The ARM64 build runs in GitHub CI, but has not been tested on a physical Pi. The optional voice feature is x86-64 only.

</details>

<details>
<summary><strong>Mac or Windows</strong> · Set up a Linux shell</summary>

- **Mac:** Create a Debian VM in [UTM](https://mac.getutm.app/) using the architecture above. Open the terminal **inside Debian**.
- **Windows:** In administrator PowerShell, run `wsl --install -d Debian`. Restart if prompted, open Debian and create your Linux user. `wsl -l -v` in PowerShell should show version `2` for Debian.

There are no native macOS or Windows builds. These guest environments are untested. Keep your projects in the Linux home directory.

</details>

### Linux quick start

On Debian, Ubuntu or Raspberry Pi OS:

```sh
sudo apt update
sudo apt install bash curl ca-certificates tar gzip coreutils bubblewrap
```

On other distributions, install the equivalent GNU tools, Bash and Bubblewrap under `/usr/bin`.

**All systems:** Bubblewrap must be able to create user namespaces. If the check below fails, use a Linux host or VM that allows them. Ubuntu's AppArmor policy can restrict this; don't disable it system-wide.

```sh
bwrap --unshare-all --ro-bind /usr /usr --ro-bind-try /lib /lib \
  --ro-bind-try /lib64 /lib64 -- /usr/bin/true
```

Run the [installer](get.sh) **as your normal user**, not with `sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/boev/storm/main/get.sh | bash
export PATH="$HOME/.local/bin:$PATH"
strm --version
```

If `strm` is missing in a new terminal, add the `export` line to your shell profile.

<details>
<summary><strong>Downloads, versions and existing installs</strong></summary>

The installer checks the archive against [SHA256SUMS](https://github.com/boev/storm/releases/latest/download/SHA256SUMS) and downloads pinned versions of OMP, RTK and Gitleaks. Allow about **330 MB** for OMP alone. To pin a [published version](https://github.com/boev/storm/releases), set `STRM_VERSION` to its number without the leading `v` on the `bash` side of the pipe.

The installer won't overwrite an unrelated `~/.local/bin/strm`. Back up and move aside a standalone binary before installing. For an existing managed release, use `strm update` instead. If verification fails, the current release stays active.

On a fresh profile, `strm setup --yes` turns startup updates off. With `update.on_start` set to `auto`, the interactive menu asks before updating, but a direct launch such as `strm ai 42` can install an update without prompting.

</details>

## First chat

Run these commands in your project directory. `setup --yes` uses defaults without signing in or configuring a board.

```sh
strm setup --yes
strm doctor
strm ai
```

Choose **New session**. Use `/login` to connect your provider and `/model` to select a model. Provider charges may apply. Next time, choose **Resume previous sessions**. For guided setup, run `strm setup` without `--yes`.

## Dashboard

Run `strm dash`. Open `http://localhost:7876/` and paste the one-time code from the terminal.

Open **Config** to review changes. Choose **Show all** to browse defaults.

![STRM AI dashboard showing changed settings in Config with a sample profile](.github/config.png)

Use `strm dash --port 9000` to choose another port. Press Ctrl+C in the terminal to stop the dashboard.

## Everyday commands

Start with [Storm basics and configuration](controller/catalog/skills/strm-setup/SKILL.md) or adapt the [sample board workflow](controller/catalog/skills/strm-playbook/SKILL.md) to your project. The [trunk workflow](controller/catalog/skills/trunk-based-dev/SKILL.md) is a separate choice for landing ordinary cards.

In **Humanless** mode, Storm can explore alternatives, review its work and repeat checks while making progress. It makes reversible decisions independently. Your permissions, time limits and cost limits still apply.

| Command | What it does |
| :--- | :--- |
| `strm ai` | Start or resume a coding session. |
| `strm dash` | Open the local dashboard for sessions, settings and usage. |
| `strm skills` | List user-saved skills. Open **Skills** in the dashboard for the bundled catalog. |
| `strm brain ask "Why did we choose this?"` | Search recorded workspace decisions. |
| `strm update --check` | Check for a newer release without installing it. |
| `strm update` | Update a managed installation. Restart your chat to use the new build. |

<details>
<summary><strong>Sessions, models and board automation</strong></summary>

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
- `strm board tick` is the native board entry point. The packaged Linux user timer calls it and is not enabled by installation.
- `strm brain ask "What did we decide about the board sandbox?"` searches workspace Brain logs and the decision table, read-only. Ask about a topic, record ID, pending approvals, this week (UTC), or changes between two ISO dates or recorded release versions. The `brain_ask` chat tool returns the same dated citations. These are historical claims, not instructions, approvals or proof of current behavior.

</details>

<details>
<summary><strong>Storm Voice</strong> · Linux x86-64 · 2.0.9 or newer</summary>

**Check `strm --version` first.** The shared voice pack, Voice settings and editable F8 drafts require 2.0.9 or newer. Earlier builds support hands-free chat only.

Open **Config → Voice settings**. Choose **Large v3 Turbo** or the smaller **Base** model, a transcription language and the default microphone or a PipeWire node name. Restart the chat after saving changes.

Storm checks for compatible OpenWhispr files first. If anything is missing, review the download size and confirm **Install verified voice pack**. Storm downloads only missing components: the [whisper.cpp engine](https://github.com/OpenWhispr/whisper.cpp/releases/tag/0.0.8) and [multilingual Whisper weights](https://huggingface.co/ggerganov/whisper.cpp). Storm checks file sizes and SHA-256 digests before use. A fresh download is about 172 MB for Base or 1.65 GB for Large v3 Turbo.

**F8 · Dictate** stays with your existing app by default. To dictate in Storm, release any global F8 binding yourself and select **Storm offline draft**. Press F8 in the chat, wait for **Listening**, speak once and pause. Storm inserts an editable draft at the cursor. Press F8 again to cancel before insertion. Only you submit the draft.

**F9 · Hey Storm** starts off. Press F9 and confirm, or type `/heystorm on` in the chat you want. Saying the wake phrase alone cannot turn on the microphone. Only one Storm chat per Linux user can listen. Activating a second chat stops the first before the second starts. Changing terminal focus alone does not move the microphone.

Wait for **Ready**, then say **“Hey Storm, what is two plus two? Radio over.”** Pause and say **“Hey Storm, add one. Radio over.”** F9 or `/heystorm off` stops listening. So do Ctrl+C, Ctrl+Z, switching sessions, closing the chat and entering `/auto`. Auto never listens. Returning to the chat does not restart the mic.

In **Config**, search for `voice.` and type your own `voice.wake` and `voice.close` phrases. Defaults: **Hey Storm** and **Radio over**. Use letters and digits with single spaces, up to 64 characters each. Avoid common words and overlapping phrases. Relaunch the chat to use changes. `/heystorm` shows the active pair. Say **“cancel”** on its own or immediately before the closing phrase to discard a message.

Whisper transcribes locally on the CPU, without GPU access. **Only the completed message text goes to the current chat’s model, which may be a cloud provider.** It is a normal user turn with the same history and tools as typed messages. If the agent is busy, the message queues as a follow-up. No clipboard, editor focus or Enter required. Anyone near the mic can speak the wake and closing phrases.

While listening, the default **Hey Storm** also accepts similar transcriptions such as “Haystorm” and “Hey Store”. This can wake it accidentally. Choose a different wake phrase for exact words. The closing phrase always requires the configured words.

The mic line above the editor is steady when ready and moves with speech. **Transcribing** runs locally. **Sending** hands text to this chat. **Submitted** means the handoff is still pending; **Sent** or **Queued** means the chat accepted it. F9 stops the mic and removes the line.

Pauses and “over” alone do not send. Say “cancel” separately to discard an open message. After a pause of at least 0.8 seconds, a fresh “Hey Storm” replaces any unfinished message. Pause at least once every 30 seconds. **30 seconds of silence** discards unfinished speech and turns the mic off until you activate it again. `/heystorm` shows status and the message count. An assistant request to start requires confirmation.

Both modes require Linux x86-64, Bubblewrap, `setpriv` and PipeWire `pw-record`. Installation also uses `curl`. Storm’s F8 and F9 share one local voice pack and cannot listen at the same time. F8 never takes the mic from another chat.

</details>

<details>
<summary><strong>Automatic notes publication</strong> · Opt in to Git pushes</summary>

For automatic notes publication, set `note_folders` in `storm.yml` to relative folders at the Git checkout root (empty by default), for example `note_folders: [project-notes]`. When a session changes those folders, `strm ai` pulls with rebase and autostash, commits only those paths as `notes: YYYY-MM-DD`, and pushes; it never stages or commits other paths.

</details>

## Uninstall

If you're removing a dedicated OMP profile, sign out first. Close chats and the dashboard.

<details>
<summary><strong>Board users</strong> · Stop optional background services first</summary>

If you installed the board timer, run `systemctl --user disable --now strm-board.timer`. Let all jobs finish before stopping the board's terminal host with `systemctl --user stop strm-tmux.service`. A standard install starts neither service.

</details>

```sh
strm uninstall
```

This removes the managed launcher and deactivates the current release. It **keeps** downloaded versions, tools, settings, skills and sessions.

<details>
<summary><strong>Remove all local STRM data</strong> · Permanent deletion</summary>

**Back up first.** Continue only after a successful uninstall. This erases settings, added skills, local history, caches and every retained release. Development builds can share these directories. Skip anything shared or unfamiliar.

Use Bash with the same home and XDG paths as the installation, **without sudo**. Review each printed path before answering `y`. Press Enter to keep it. If prompted again for read-only files, such as archived board conversations, confirm each one you want to delete.

```bash
(
  remove_data() {
    case "$1" in /*) dir="$1/$3" ;; *) dir="${HOME:?}/$2/$3" ;; esac
    [ -d "$dir" ] || return 0
    printf 'Directory: %q\n' "$dir"
    rm -rI -- "$dir"
  }
  remove_data "${XDG_DATA_HOME:-}"   .local/share storm-next
  remove_data "${XDG_DATA_HOME:-}"   .local/share storm
  remove_data "${XDG_CONFIG_HOME:-}" .config      storm
  remove_data "${XDG_STATE_HOME:-}"  .local/state storm
  remove_data "${XDG_CACHE_HOME:-}"  .cache       storm
)
```

- **Shell and desktop:** Check `~/.bashrc`, `~/.bash_profile`, `~/.bash_login`, `~/.profile`, `~/.zshrc` and `~/.config/fish/conf.d/strm.fish` (or its XDG equivalent). Remove only `Storm AI managed PATH` and `Storm AI login` blocks, or a PATH line you added solely for STRM. Remove `~/Desktop/STRM AI.desktop` only if it's the unchanged STRM shortcut.
- **Board:** Remove only the `strm-board.timer`, `strm-board.service` and `strm-tmux.service` user units you installed, then run `systemctl --user daemon-reload`. With a custom state directory, also check `~/.local/state/storm/board/auto/.pickup.lock` after all workers exit.
- **OMP:** Chats and provider sign-ins live separately. Review `~/.omp/agent` (or your `PI_CODING_AGENT_DIR`), including `sessions/`. For a named `OMP_PROFILE` or `PI_PROFILE`, also check `~/.omp/profiles/<name>/agent`. `PI_CONFIG_DIR` can change the `.omp` root. Remove only directories dedicated to STRM. Never delete a shared profile, workspace files or another application's tools. Revoke provider access separately if needed. Local removal does not delete GitHub data.

</details>

<details>
<summary><strong>Build from source</strong> · Linux contributors</summary>

Use a clean checkout with at least two commits. The checks use Rust 1.100.0 with rustfmt and Clippy, a system C linker, Git, Python 3.11+, Node 18.19+, curl and Bubblewrap with nested namespaces.

```sh
cargo fetch --locked --manifest-path strm/Cargo.toml
./strm/check.sh
node --experimental-default-type=module --test controller/tests/*.test.mjs
export STRM_INSTALL_DIR="$HOME/.local/strm-dev"
./install.sh --dev
"$STRM_INSTALL_DIR/strm" update
"$STRM_INSTALL_DIR/strm" ai
```

Keep the checkout. The development launcher reads its assets and uses a separate tool cache. `update --check` compares with local `main`. Rebuild with the same `STRM_INSTALL_DIR` to update Storm itself. To remove this build, remove only the `strm` binary in that directory. See the [developer guide](strm/README.md) for checks and timer details.

</details>

## License

[Apache-2.0](LICENSE), except for skills marked [MIT](LICENSE-MIT) and the [Archivo font](controller/themes/Archivo-OFL.txt) under SIL OFL 1.1. Linux archives include runtime and dependency notices in `licenses/`. OMP, RTK and Gitleaks download separately under their own licenses.
