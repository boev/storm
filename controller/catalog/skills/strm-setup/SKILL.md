---
name: strm-setup
description: Use when someone asks to inspect, set up, repair, or change Storm AI settings, including “help me with my setup”; guide a consent-first conversation from live model and setup-plan output.
license: Apache-2.0
metadata:
  category: storm
  tags: setup, configuration, troubleshooting
  version: "1.0.0"
compatibility: Any assistant with shell access; install requires internet access and Linux.
---

# Set up Storm AI together

Use this skill when someone asks to install Storm and configure it with them. Work conversationally, explain choices in plain language, and use current command output rather than remembered provider or model details.

## Safety and consent

- The person's request to install Storm authorizes the requested installation, not sign-in, spending, board access, or unrelated system changes.
- Ask before each sign-in and before any choice that may incur charges. Explain the provider, sign-in method, billing boundary, and any uncertainty first. Never ask the person to paste a key or token into chat or a command; let them enter it only at Storm's protected prompt or the provider's browser page.
- Never inspect credential stores. Do not invent provider status, prices, limits, model names, or unsupported setup commands.
- A model listing, setup plan, or doctor pass does not prove a live model call works. Do not make a billed test call without separate approval.
- The plan contains configuration details. Storm saves it in its own state folder with mode `0600`; show and explain its contents before applying it.

## Read-only inspection of an existing setup

When Storm is already installed or the person asks what changed, first inspect the reported state:

```sh
strm config --json
strm doctor --json
strm models --json
```

Explain findings from these outputs only. `doctor` checks installation/configuration but does not prove a live model call or billing status; the live model catalog reports provider sign-in state but does not reveal credentials. Never inspect auth stores. For one setting, use `strm config <setting>` to explain its effective value and source. This inspection is read-only; any requested change still goes through a reviewed `strm setup plan --json` and an explicitly approved `strm setup apply`.

## Conversation

### 1. Understand what they want

Briefly ask about the person's work, preferred provider/account, privacy constraints, expected spend, board use, and desired autonomy. This is optional; do not make them answer questions that are irrelevant. Offer `neutral` as the provider-independent default.

If they have already installed Storm, do not reinstall it. Otherwise show and run the project's current install line:

```sh
curl -fsSL https://raw.githubusercontent.com/boev/storm/main/get.sh | bash
```

Explain that this downloads and runs Storm's installer. Do not add flags that install system packages or skip checks unless the person explicitly asks and approves.

### 2. Discover current options

Run:

```sh
strm models --json
```

Explain the provider authentication status and model role-fit fields using this output. Use the live catalog; do not select a model from memory. A provider with an existing sign-in can be selected without a cross-family requirement. The configured review policy can use one model twice, in separate read-only contexts with different review focuses.

If catalog or authentication status is unknown, say what could not be verified and pause rather than guessing.

Signed-out providers may be absent from the model catalog. Let the person use interactive `strm setup` → **Sign in to another provider with OMP** or `/login` in `strm ai`. Rerun discovery and make a fresh plan after sign-in. Never infer a provider ID from a missing row.

### 3. Propose a setup plan

F8 Dictate belongs to the user's dictation app and edits drafts. For hands-free chat, use the `heystorm` tool only on request: omit `mode` to check, or set `on` or `off`. Starting the mic through the tool requires terminal confirmation. F9 toggles it. `/heystorm on` and `/heystorm off` are the direct controls. Whisper listens in the background, transcribes locally and sends each completed message to the current chat’s selected model, which may be remote. No saved start preference.

`/heystorm` shows the active phrases. Defaults: “Hey Storm … Radio over”. Users can type both phrases in dashboard Config by searching `voice.`. For an assisted change use the reviewed setup plan with `--want 'set:voice.wake=Hello Atlas' --want 'set:voice.close=End message'`, substituting only the user's requested settings. User scope only; relaunch the chat to pick up changes.

Use the `neutral` profile. Use the provider IDs reported by `strm models --json` in `--want provider:<id>` only after agreeing which provider to use. The plan also accepts `model:<role>=<selector>`. For a board, ask for both the repository and project value, then use `--want board:<owner/repository>` and `--want project:<value>`. Do not enable a board the person has not requested.

Run the plan command. Storm saves the exact plan in its own state folder with private permissions and prints the saved path in the JSON:

```sh
strm setup plan --json --profile neutral
```

Add only the `--want` values the person approved. Read the JSON and explain:

- `found`: live providers and models, authentication state, and role fit.
- `config`: the exact proposed Storm settings and model selectors.
- `steps`: each setup action, including provider, sign-in method, and any board changes.
- `requirements`: anything still missing, such as a provider choice, board details, or an approved limit.

Discuss role fit, reported context/size and cost class, the review fallback, update behavior, privacy, and board on/off. Do not claim a general spend cap unless the plan/config actually sets one. If the person wants a budget or a board limit that the plan cannot express, explain that gap; do not edit the JSON or silently choose an amount. Obtain approval before any separate config change, then generate and review a fresh plan.

If a provider is already available in OMP, Storm can use its reported models. If a desired provider has no supported sign-in action, do not guess a command: explain the requirement shown in the plan and ask the person to connect it through their trusted OMP/provider flow, then rerun discovery and planning.

### 4. Ask before applying

Read out each sign-in action and its method (`browser` or protected API-key prompt), and explain any separate or metered billing. Ask the person to approve the exact plan and each sign-in/paid choice. If any requirement remains unresolved, pause and explain it; never apply a partial plan as if setup were complete.

Only after approval, run `strm setup apply`. It applies the last plan saved by Storm. If more than one plan has been generated, review the currently saved plan again before applying it. An explicit JSON plan path can also be passed when needed.

`strm setup --yes` only initializes safe local defaults; it does not apply a saved plan or sign in. Use `strm setup apply --yes` only after the person approves the exact plan, including each external action.

Storm verifies the approved configuration and reports sign-ins. If a browser or protected prompt appears, let the person complete it. Never copy credentials into the plan file or conversation.

### Board setup in the same plan/apply flow

For an explicitly requested board, collect the private `owner/repo` and exact Project title. Use `--want board:<owner/repo> --want project:<title> --want board-mode:join` for an existing Project, or `--want board-mode:create` for a new one. Add `--want board-adopt:yes` only if the person also approves provisioning the manual-work label. Review the intended project, contract lanes, and any GitHub changes before applying. After apply, run `strm board verify` and `strm board status`; pickup must remain paused. Do not start or enable a scheduler.

If apply reports a partial result, read the completed steps and recovery instructions before taking another action. If Project creation may have happened, inspect the named repository and Project before retrying; undo cannot remove it.

### 5. Verify and hand back

Run:

```sh
strm doctor --json
```

Explain unknown checks. Doctor does not make a model call. `strm setup undo` restores only the previous Storm config and refuses to overwrite later edits. It does not sign out providers or undo GitHub changes.

Finish with a short summary of the person's selected profile, configured roles/models, review policy, update behavior, board state, any approved limits, and unresolved items. Show how to start with:

```sh
strm ai
```

## Stable source

After the repository is public, this skill is available at:
`https://raw.githubusercontent.com/boev/storm/main/controller/catalog/skills/strm-setup/SKILL.md`
