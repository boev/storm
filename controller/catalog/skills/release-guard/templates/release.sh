#!/usr/bin/env bash
# Run from a reviewed operator checkout, never an agent-writable release authority.
set +x
set -euo pipefail
umask 077
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_COUNT=0
export TF_IN_AUTOMATION=1 TF_INPUT=0
unset TF_CLI_ARGS TF_CLI_ARGS_plan TF_CLI_ARGS_apply TF_WORKSPACE
unset TF_CLI_CONFIG_FILE TF_PLUGIN_CACHE_DIR TF_PLUGIN_CACHE_MAY_BREAK_DEPENDENCY_LOCK_FILE
fail() { printf 'BLOCKED: %s\n' "$1" >&2; exit 1; }
for tool in git jq terraform sha256sum stat realpath mktemp tar grep; do
  command -v "$tool" >/dev/null || fail "missing prerequisite: $tool"
done
git_safe() { command git -c core.fsmonitor=false -c core.hooksPath=/dev/null "$@"; }
HERE="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(git_safe -C "$HERE" rev-parse --show-toplevel 2>/dev/null)" || fail 'operator Git checkout required'
MANIFEST="$HERE/release-manifest.json"
TEMP='' WORK=''
cleanup() { if [[ -n "$TEMP" ]]; then rm -rf -- "$TEMP"; fi; }
trap cleanup EXIT
hash() { local value; read -r value _ < <(sha256sum -- "$1"); printf '%s' "$value"; }
external() {
  [[ "$1" == /* && "$(realpath -e -- "$1")" == "$1" ]] || fail 'canonical nonsymlink path required'
  case "$1" in "$ROOT"|"$ROOT"/*) fail 'artifacts must be outside checkout';; esac
}
private_dir() {
  external "$1"
  [[ -d "$1" && ! -L "$1" && "$(stat -c '%u:%a' -- "$1")" == "$EUID:700" ]] || fail 'private directory requires owner and mode 0700'
}
protected() {
  [[ -f "$1" && ! -L "$1" && "$(stat -c '%u:%a:%h' -- "$1")" == "$EUID:600:1" ]] || fail 'protected file requires owner, mode 0600 and single link'
  external "$1"
  private_dir "${1%/*}"
}
# The templates and project adapter are committed release inputs, not ambient commands.
for name in release.sh release-manifest.json manifest-guard.jq plan-guard.jq; do
  [[ -f "$HERE/$name" && ! -L "$HERE/$name" && "$(realpath -e -- "$HERE/$name")" == "$HERE/$name" ]] || fail 'unsafe release input'
  git_safe -C "$ROOT" ls-files --error-unmatch -- "$HERE/$name" >/dev/null 2>&1 || fail 'release inputs must be committed'
done
jq -e -f "$HERE/manifest-guard.jq" "$MANIFEST" >/dev/null 2>&1 || fail 'manifest incomplete or outside default policy'
ADAPTER="$ROOT/$(jq -r .adapter "$MANIFEST")"
TF_DIR="$ROOT/$(jq -r .terraform_dir "$MANIFEST")"
[[ -f "$ADAPTER" && ! -L "$ADAPTER" && "$(realpath -e -- "$ADAPTER")" == "$ADAPTER" ]] || fail 'reviewed project adapter required'
[[ -d "$TF_DIR" && "$(realpath -e -- "$TF_DIR")" == "$TF_DIR" ]] || fail 'initialized project Terraform directory required'
git_safe -C "$ROOT" ls-files --error-unmatch -- "$ADAPTER" >/dev/null 2>&1 || fail 'adapter must be committed'
export RELEASE_MANIFEST="$MANIFEST" RELEASE_PROJECT_ROOT="$ROOT"
clean() {
  [[ "$(git_safe -C "$ROOT" rev-parse HEAD)" == "$SOURCE" ]] || fail 'frozen HEAD mismatch'
  [[ -z "$(git_safe -C "$ROOT" status --porcelain --untracked-files=all)" ]] || fail 'dirty tree'
}
confirm() {
  local answer
  [[ -t 0 && -t 1 ]] && { exec 9<>/dev/tty; } 2>/dev/null || fail 'operator TTY required (stdin is not approval)'
  printf 'Type %s: ' "$1" >&9
  IFS= read -r answer <&9 || fail 'operator TTY confirmation unavailable'
  exec 9>&-
  [[ "$answer" == "$1" ]] || fail 'confirmation mismatch'
}
identity() {
  bash "$ADAPTER" identity >"$TEMP/identity.json" 2>"$WORK/identity.error" || fail 'identity probe failed'
  jq -e --slurpfile m "$MANIFEST" '. == ($m[0] | {project,account,region,backend})' "$TEMP/identity.json" >/dev/null 2>&1 || fail 'identity mismatch'
}
scan_gate() {
  jq -e --arg image "$IMAGE" '
    .image == $image and .status == "COMPLETE"
    and (.findings | type == "object" and keys == ["CRITICAL","HIGH","INFORMATIONAL","LOW","MEDIUM","UNDEFINED"] and all(.[]; . == 0))
  ' "$WORK/scan.json" >/dev/null 2>&1 || fail 'scan gate'
}
plan_guard() {
  terraform -chdir="$TF_DIR" show -json "$WORK/plan.tfplan" >"$TEMP/plan.json" 2>"$WORK/show.error" || fail 'saved plan inspection failed'
  jq -e --slurpfile manifest "$MANIFEST" --arg image "$IMAGE" -f "$HERE/plan-guard.jq" "$TEMP/plan.json" >/dev/null 2>&1 || fail 'plan guard'
}
toolchain() {
  terraform -chdir="$TF_DIR" version -json >"$1" 2>"$WORK/version.error" || fail 'Terraform version probe failed'
  jq -e '
    (.terraform_version | type == "string" and length > 0)
    and (.platform | type == "string" and length > 0)
    and (.provider_selections | type == "object" and all(.[]; type == "string" and length > 0))
  ' "$1" >/dev/null 2>&1 || fail 'Terraform version metadata invalid'
}
new_temp() {
  TEMP="$(mktemp -d "$WORK/private.XXXXXXXX")"
  mkdir -m 700 -- "$TEMP/docker" "$TEMP/source"
  export DOCKER_CONFIG="$TEMP/docker"
}
stage() {
  [[ $# == 2 && "$1" =~ ^[0-9a-f]{40}$ ]] || fail 'usage: release.sh stage FULL_SHA EXTERNAL_PRIVATE_ARTIFACT_ROOT'
  SOURCE="$1"
  clean
  private_dir "$2"
  confirm "STAGE $(jq -r .project "$MANIFEST") $SOURCE $(hash "$MANIFEST")"
  WORK="$(mktemp -d "$2/stage.XXXXXXXX")"
  new_temp
  identity
  toolchain "$WORK/terraform.json"
  protected "$WORK/terraform.json"
  local -a paths
  mapfile -t paths < <(jq -r '.source_paths[]' "$MANIFEST")
  # Refuse symlinks/gitlinks in the allowlisted archive; never follow them in builds.
  git_safe -C "$ROOT" ls-tree -r "$SOURCE" -- "${paths[@]}" >"$TEMP/tree"
  [[ -s "$TEMP/tree" ]] || fail 'source allowlist is empty'
  if grep -Eq '^(120000|160000) ' "$TEMP/tree"; then fail 'source symlink or gitlink forbidden'; fi
  git_safe -C "$ROOT" archive --format=tar "$SOURCE" -- "${paths[@]}" | tar -xf - -C "$TEMP/source" || fail 'frozen source export failed'
  bash "$ADAPTER" build "$TEMP/source" "$WORK" >"$WORK/build.log" 2>&1 || fail 'build/publish failed; unknown outcome means stop, no retry'
  protected "$WORK/build.json"
  protected "$WORK/inventory.json"
  IMAGE="$(jq -er '.image | select(type == "string" and test("^[a-z0-9][a-z0-9./:_-]*@sha256:[0-9a-f]{64}$") and (endswith("0" * 64) | not))' "$WORK/build.json" 2>/dev/null)" || fail 'immutable image identity required'
  bash "$ADAPTER" scan "$IMAGE" "$WORK/scan.json" >"$WORK/scan.log" 2>&1 || fail 'scan gate: scanner failed'
  protected "$WORK/scan.json"
  scan_gate
  # These nonsecret identity anchors must be declared by the project configuration.
  export TF_VAR_release_project="$(jq -r .project "$MANIFEST")" TF_VAR_release_account="$(jq -r .account "$MANIFEST")"
  export TF_VAR_release_region="$(jq -r .region "$MANIFEST")" TF_VAR_release_backend="$(jq -c .backend "$MANIFEST")" TF_VAR_release_image="$IMAGE"
  terraform -chdir="$TF_DIR" plan -input=false -lock-timeout=5m -out="$WORK/plan.tfplan" >"$WORK/plan.log" 2>&1 || fail 'plan failed; reconcile before restaging'
  protected "$WORK/plan.tfplan"
  plan_guard
  clean
  jq -n --slurpfile m "$MANIFEST" --arg source "$SOURCE" --arg image "$IMAGE" \
    --arg manifest "$(hash "$MANIFEST")" --arg manifest_guard "$(hash "$HERE/manifest-guard.jq")" \
    --arg guard "$(hash "$HERE/plan-guard.jq")" --arg script "$(hash "$HERE/release.sh")" --arg adapter "$(hash "$ADAPTER")" \
    --arg inventory "$(hash "$WORK/inventory.json")" --arg build "$(hash "$WORK/build.json")" \
    --arg scan "$(hash "$WORK/scan.json")" --arg plan "$(hash "$WORK/plan.tfplan")" \
    --slurpfile terraform "$WORK/terraform.json" --arg terraform_sha "$(hash "$WORK/terraform.json")" \
    '{schema_version:1,scope:($m[0]|{project,account,region,backend,allowed_resources}),source_sha:$source,infra_sha:$source,image:$image,
      manifest_sha256:$manifest,manifest_guard_sha256:$manifest_guard,guard_sha256:$guard,script_sha256:$script,adapter_sha256:$adapter,
      inventory_sha256:$inventory,build_sha256:$build,scan_sha256:$scan,plan_sha256:$plan,
      terraform_version:$terraform[0],terraform_sha256:$terraform_sha}' >"$WORK/receipt.json"
  hash "$WORK/plan.tfplan" >"$WORK/plan.sha256"
  protected "$WORK/receipt.json"
  printf '\nREADY_FOR_INDEPENDENT_REVIEW work=%s plan_sha256=%s receipt_sha256=%s\nSTOP: stage never authorizes ship.\n' "$WORK" "$(hash "$WORK/plan.tfplan")" "$(hash "$WORK/receipt.json")"
}
ship() {
  [[ $# == 4 && "$2" =~ ^[0-9a-f]{64}$ && "$3" =~ ^[0-9a-f]{64}$ ]] || fail 'usage: release.sh ship WORK PLAN_SHA256 RECEIPT_SHA256 PROTECTED_AUTHORIZATION'
  WORK="$1"
  private_dir "$WORK"
  local file key
  for file in receipt.json plan.tfplan plan.sha256 build.json scan.json inventory.json terraform.json; do protected "$WORK/$file"; done
  [[ "$(hash "$WORK/receipt.json")" == "$3" ]] || fail 'receipt checksum mismatch'
  jq -e --slurpfile m "$MANIFEST" --arg plan "$2" '
    .schema_version == 1 and .scope == ($m[0]|{project,account,region,backend,allowed_resources})
    and .plan_sha256 == $plan and .source_sha == .infra_sha and (.source_sha|test("^[0-9a-f]{40}$"))
  ' "$WORK/receipt.json" >/dev/null 2>&1 || fail 'receipt scope mismatch'
  SOURCE="$(jq -r .source_sha "$WORK/receipt.json")"
  IMAGE="$(jq -r .image "$WORK/receipt.json")"
  clean
  [[ "$(hash "$WORK/plan.tfplan")" == "$2" && "$(<"$WORK/plan.sha256")" == "$2" ]] || fail 'artifact checksum mismatch'
  for file in manifest manifest_guard guard script adapter inventory build scan terraform; do
    case "$file" in
      manifest) key="$MANIFEST";; manifest_guard) key="$HERE/manifest-guard.jq";; guard) key="$HERE/plan-guard.jq";;
      script) key="$HERE/release.sh";; adapter) key="$ADAPTER";; *) key="$WORK/$file.json";;
    esac
    [[ "$(hash "$key")" == "$(jq -r --arg k "${file}_sha256" '.[$k]' "$WORK/receipt.json")" ]] || fail 'artifact checksum mismatch'
  done
  new_temp
  identity
  toolchain "$TEMP/terraform.json"
  jq -e --slurpfile receipt "$WORK/receipt.json" '. == $receipt[0].terraform_version' "$TEMP/terraform.json" >/dev/null 2>&1 || fail 'Terraform toolchain changed after stage'
  scan_gate
  plan_guard
  protected "$4"
  bash "$ADAPTER" verify-approval "$WORK/receipt.json" "$4" >"$WORK/approval.log" 2>&1 || fail 'approval verification failed'
  bash "$ADAPTER" pre-ship "$WORK/receipt.json" "$4" >"$WORK/pre-ship.log" 2>&1 || fail 'maintenance/snapshot gate failed'
  confirm "SHIP $(jq -r .project "$MANIFEST") $2 $3"
  clean
  mkdir -m 700 -- "$WORK/apply.started" 2>/dev/null || fail 'apply attempt already recorded: reconcile, never retry'
  # No init, implicit plan, var overrides, auto-retry, migration or resume here.
  terraform -chdir="$TF_DIR" apply -input=false -lock-timeout=5m "$WORK/plan.tfplan" >"$WORK/apply.log" 2>&1 || fail 'unknown apply outcome: stop, retain safe zero, reconcile; never retry automatically'
  printf '\nAPPLIED_NOT_RELEASE_COMPLETE work=%s plan_sha256=%s\nContinue only the separately authorized runbook migration/resume/final gates.\n' "$WORK" "$2"
}
mode="${1:-}"; [[ $# -gt 0 ]] && shift
case "$mode" in stage) stage "$@";; ship) ship "$@";; *) fail 'usage: release.sh stage|ship (see RELEASE.md)';; esac
