<p align="center">
  <img src=".github/strm.svg" width="100%" alt="STRM AI">
</p>

<p align="center">
  <strong>AI coding sessions in your terminal.</strong><br>
  Resume a chat, review a skill, or work through a GitHub board with a team of agents.
</p>

<p align="center">
  <a href="https://github.com/boev/storm/actions/workflows/install-lifecycle.yml?query=branch%3Amain+event%3Apush"><img src="https://github.com/boev/storm/actions/workflows/install-lifecycle.yml/badge.svg?branch=main&amp;event=push" alt="Rust checks on main"></a>
  <a href="https://github.com/boev/storm/actions/workflows/install-lifecycle.yml?query=branch%3Amain+event%3Apush"><img src="https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fboev%2Fstorm%2Fbadges%2Fcoverage.json" alt="Rust lines run by the tests"></a>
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

Look for **`aarch64` and `64`**. A 64-bit kernel can still run a 32-bit OS. If you see `armv7l` or `32`, use a 64-bit OS on a compatible Pi. The ARM64 build runs in GitHub CI, but has not been tested on a physical Pi.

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

The installer checks the archive against [SHA256SUMS](https://github.com/boev/storm/releases/latest/download/SHA256SUMS) and downloads pinned versions of OMP, RTK and Gitleaks. Allow about **390 MB** for OMP alone. To pin a [published version](https://github.com/boev/storm/releases), set `STRM_VERSION` to its number without the leading `v` on the `bash` side of the pipe.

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

Run `strm dash`. It opens in your browser. Without one, or over SSH, open the printed link. The link works once. Run `strm dash` again for a new link to the same dashboard. If another program uses port 7876, Storm takes the next free port.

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
| `strm skills connect URL` | Connect an HTTPS skills server, or `http://127.0.0.1` for local testing. |
| `strm skills available` | List skills offered by the connected server. |
| `strm skills add NAME` | Stage a listed server skill for normal review and approval. |
| `strm skills disconnect` | Remove the server connection; saved skills remain. |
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
- A card is one GitHub issue holding one story. Keep its tasks as a checklist on the same card; see the [board guide](packs/board/SKILL.md).
- Name a second lead model from another provider and board work continues there when the first reaches its limit: `orchestrator: openai-codex/MODEL,anthropic/MODEL`.
- **Automatic Board Pickup** selects On or Off. Off prevents new automatic claims; it does not cancel running work. On does not start or install a timer.
- **Advanced → Dashboard and Configs → Automation** shows pickup decisions and one row per topic. Expand a row for recent runs and the GitHub issue. In **Config**, search for **Ask for folder** to choose a folder each time you select **New session**. By default it uses the current workspace.
- Ask for setup help in a chat or open `strm dash` → Config → Show all. Search `omp.` for descriptions, sources and edits. `strm doctor` checks the installation and shows optional OMP features for the next launch.
- `strm board tick` is the native board entry point. The packaged Linux user timer calls it and is not enabled by installation.
- `strm brain ask "What did we decide about the board sandbox?"` searches workspace Brain logs and the decision table, read-only. Ask about a topic, record ID, pending approvals, this week (UTC), or changes between two ISO dates or recorded release versions. The `brain_ask` chat tool returns the same dated citations. These are historical claims, not instructions, approvals or proof of current behavior.

</details>

<details>
<summary><strong>What Storm may use</strong> · Models, web and skills</summary>

Storm uses what you name and blocks the rest. Set these in **Config** or `storm.yml`.

| Setting | Values | Effect |
| :--- | :--- | :--- |
| `providers` | `claude`, `openai`, `both`, `custom`, `all` | `custom` allows only providers named under `models`, and nothing if you name none. `all` allows the ones you sign in to. Open catalogs, local servers and cloud keys found on the computer stay off until a model role names them. |
| `web.search` | `provider`, `off`, `[brave, kagi]` | `provider` uses your model provider's own search. A list uses exactly those engines, in order. |
| `web.sites` | `any`, `[docs.rs, github.com]` | A list also covers subdomains. This computer (`localhost`) is always allowed. |
| `omp.skills.includeSkills` | `[strm-setup]` | Empty loads every installed skill. |

Helper jobs such as titles and summaries use your `smol` model, or `default`. Set at least one of them, otherwise OMP picks from the providers you allow. Free models are not offered in setup.

`web.sites` checks the addresses an agent asks a tool to open. A program can still build an address by itself, and a provider's search reads pages on its own servers. It is not a firewall.

OMP's sharing, live streaming, tool reports, telemetry and image uploads are locked off. At startup OMP still downloads its public model list from `catalog.stencil.so` and checks a version number at `registry.npmjs.org`. Neither request contains your prompts. The list is how a new model becomes available between OMP releases.

</details>

<details>
<summary><strong>Dictation</strong> · Speech stays on this computer</summary>

Turn on **Dictation** in Config, or run `strm config set omp.stt.enabled true`. Restart the chat, hold **Space**, speak and release. The first use downloads a speech model of about 800 MB for 25 European languages. For a smaller one, set `models.dictation` to `local/whisper-base`. Storm refuses cloud speech models. The text goes to your chat model once you send it.

To start and stop with one key press instead of holding Space, add `app.stt.toggle: F9` to `~/.omp/agent/keybindings.yml`.

**Send by voice.** Two phrases are off until you set them, in Config or here:

```sh
strm config set dictation.end "over and out submit"   # say this to send the message
strm config set dictation.start "Hey Storm"           # optional: leaves out what you said before it
```

Restart the chat, press F9 once and speak: “Hey Storm, open the billing page. Over and out submit.” Storm sends the message about a second after you pause, and you can go straight on with the next one. Without a start phrase, the end phrase works like Enter: it sends everything in the input box, including what you typed before.

- A phrase needs two or more words. It only has to sound right: “Haystorm”, “Here Storm” or just “Storm” at the start of a sentence work too, and commas do not matter. For very different spellings, use a list: `[over charlie, over sharley]`.
- If no start phrase was heard, Storm sends everything you said.
- A phrase that you type or paste sends nothing; it has to be spoken.
- Let Storm send the message before you press a key or F9. After a key press, what is in the box counts as your own draft.
- The microphone stays on until you press F9 again. Anyone near it can send a message, and everything it hears appears in the input box.

</details>

<details>
<summary><strong>Automatic notes publication</strong> · Opt in to Git pushes</summary>

For automatic notes publication, set `note_folders` in `storm.yml` to relative folders at the Git checkout root (empty by default), for example `note_folders: [project-notes]`. When a session changes those folders, `strm ai` commits only those paths as `notes: YYYY-MM-DD` and pushes. If the branch has other unpushed commits, or upstream conflicts, the notes stay committed locally and Storm says so. It never stages, commits or pushes your other work.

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
