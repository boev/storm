# Project release contract — fill and review before use

**NOT AUTHORIZED.** Fill every `REPLACE_ME`, implement the adapter, review the complete source/guard and exercise the synthetic consumer path before any real operation. This is a template, not a production deployment tool or an approval service. Default policy is deliberately narrow: new IAM/DNS/data authority, replacements/deletes, unknown values and output changes need a new reviewed project-specific guard. Never add a `--force` escape hatch.

## 1. Scope and prerequisites

- Project/application: `REPLACE_ME`; account/operator identity: `REPLACE_ME`; region: `REPLACE_ME`.
- Backend type, exact state identity (including endpoint/bucket/key as applicable), workspace: `REPLACE_ME`. List shared-data owners and separately scoped states; never inspect raw state or switch/init a real backend as preparation.
- Trusted operator checkout/environment: `REPLACE_ME`; source/security reviewer and independent plan-review trust root: `REPLACE_ME`.
- Manifest: `release-manifest.json`; schema: `release-manifest.schema.json`; executable structural/policy validator: `manifest-guard.jq`. Exact allowed address/type/actions and top-level after-values belong in `allowed_resources`. `$IMAGE` means the immutable image returned by the build, not an unconstrained mutable attribute. The schema is descriptive; the script executes the stricter jq validator. Paths are relative to the project Git root. No symlink source/adapter/config paths; no credentials or secret-bearing inputs in this manifest.
- Pin Terraform/provider/dependency/scanner/base versions and reviewed lockfiles. Stage records `terraform version -json` in the receipt and ship rechecks the exact Terraform/platform/provider selections. The script clears ambient `TF_CLI_CONFIG_FILE` and plugin-cache overrides; the operator's remaining default CLI configuration is still a reviewed prerequisite. Default plan JSON contract is format 1.2 with explicit `complete=true`, `errored=false`, `applyable=true`, `resource_drift:[]`, `deferred_changes:[]` and `output_changes:{}`; missing required fields block rather than silently defaulting to safe values. Test actual pinned tool behavior before approving a project adaptation. Required tools: Bash, Git, jq, Terraform, GNU coreutils, tar, grep, project build/scan tooling; Python 3 is required only for the offline tests.
- Declare nonsecret Terraform variables `release_project`, `release_account`, `release_region`, `release_backend` (object with type/identity/workspace), and `release_image`. Identity anchors bind intent, **not** provider credentials: the adapter must independently verify the actual initialized provider account/region/backend/workspace, provider aliases and cross-account/resource references. The plan guard must be extended/reviewed for actual provider-specific nested security contracts.
- Configure ignored/private external artifact storage and masks for plans/state/auth. Ensure no tracked or ignored build inputs can inject credentials. Never mount host Docker/Podman sockets into a coding box to satisfy release prerequisites.

## 2. Implement the project's committed adapter

Set `adapter` to a reviewed shell file in the operator checkout. `release.sh` invokes it with Bash and fails on every nonzero exit. It receives `RELEASE_MANIFEST`, `RELEASE_PROJECT_ROOT`, and private temporary `DOCKER_CONFIG`; it must not read ambient working-tree build inputs or write source. All outputs/logs are private, but still must exclude credentials/private records. The adapter has exactly these interfaces:

| Operation | Arguments and required behavior |
|---|---|
| `identity` | No arguments. Read-only authoritative probe of actual caller, provider region, initialized backend/state identity and workspace. Emit **only** JSON `{project,account,region,backend}` exactly matching the manifest. Do not echo configured values as a substitute for observing the environment; never emit auth responses or state. |
| `build` | `EXPORTED_SOURCE_DIRECTORY WORK_DIRECTORY`. Build solely from the allowlisted committed archive, validate pinned context/base/default user/hardening, publish one immutable source tag only under explicit stage permission, resolve the registry digest, and write `build.json` with `{image:"registry/path@sha256:..."}` plus nonsecret resolved `inventory.json`, both mode 0600. A collision or unknown publish outcome blocks, no overwrite/rebuild retry. Use the provided private Docker config and password-stdin; never build-arg/COPY/auth ENV credentials. |
| `scan` | `IMMUTABLE_IMAGE SCAN_JSON_PATH`. Complete a real approved scanner for that exact digest and write mode 0600 JSON `{image,status:"COMPLETE",findings:{CRITICAL:0,HIGH:0,MEDIUM:0,LOW:0,INFORMATIONAL:0,UNDEFINED:0}}`. Map every scanner severity deliberately; unknown/incomplete results fail, never emit fake zeroes. |
| `verify-approval` | `RECEIPT_PATH PROTECTED_AUTHORIZATION_PATH`. Verify authenticity against a separately operator-controlled trust root, independent reviewer identity distinct from author, human owner authority, expiry/window and exact **receipt hash** (which binds source/infra/image/scan/inventory/plan/scope). Both independent review and human phase authorization are required. Never accept a self-authored boolean or unverified name; never use the synthetic test verifier for production. |
| `pre-ship` | `RECEIPT_PATH PROTECTED_AUTHORIZATION_PATH`. Recheck scan freshness/applicability to the exact digest and live baseline. Require maintenance/snapshot/migration gates only for a release touching data/schema; otherwise verify an independently reviewed not-applicable reason. Where applicable, verify the authorized maintenance window, no competing jobs/writers, exact available/encrypted snapshot, safe zero and preserved rollback policy. Verify current backend/account/provider scope remains exact. Read/check only; applicable maintenance mutations are separately authorized runbook actions, not hidden here. |

These hooks are project implementation obligations, not supplied permissive defaults. The synthetic test adapter only exercises invented local fixtures and deliberately does **not** authenticate real humans. Production approvals require independently controlled infrastructure; a privileged agent can bypass an editable script/TTY.

## 3. Freeze and stage only

Freeze full reviewed app/infra SHA **including runbook/manifest/adapter/guards/locks**. Tree must be clean, including untracked files. Obtain human owner permission for stage's actual network/build/publish/scan/plan/locking operations: **stage is not read-only**. Use an already initialized, scoped operator environment. No real backend init, credential/tfvars edits, source surgery or raw state reads.

Create a canonical operator-owned artifact root outside Git, mode 0700. Run the project's canonical command, filling its arguments deliberately:

```text
bash ops/release.sh stage FULL_REVIEWED_SHA EXTERNAL_PRIVATE_ARTIFACT_ROOT
```

The terminal displays the exact `STAGE PROJECT SOURCE_SHA MANIFEST_SHA256` phrase. Stage exports only allowlisted committed files, builds/scans, saves and guards the plan, writes the SHA-256/receipt, cleans temporary source/auth and reports `READY_FOR_INDEPENDENT_REVIEW`. Record protected WORK path, plan hash and receipt hash. **STOP. No apply/migration/maintenance/resume permission follows from this verdict.**

## 4. Independent review and human approval gate

Privately inspect the exact saved plan, source/infra SHA, image, inventory, scan, plan/receipt hashes and scope. Review all resource actions, IAM/DNS/data denial, cost/exposure, provider identity, security invariants and recovery. Fresh independent review must authenticate AGREE, not merely pass a guard. A human owner authorizes those exact identities, phases and window. Store the verifier's authorization document outside Git, operator-owned 0600 in a 0700 directory. Any identity change invalidates approval. A saved phase is evidence, not permission.

## 5. Maintenance and snapshot — separate approved actions

Maintenance/snapshot/migration gates apply **only when the release touches data/schema**; otherwise record an independently reviewed not-applicable reason and do not invent downtime, snapshots or migrations. For applicable gates, record exact commands and evidence paths here: `REPLACE_ME`. Before stopping service, check the exact snapshot name: **only the provider's explicit not-found error**, such as `DBSnapshotNotFound`, proves it free. A collision, AccessDenied, expired credentials or any other error blocks **before scale-to-zero**; never treat an arbitrary failed query as availability. Approve the data-owner boundary and enough recovery time; stop conflicting schedules/writers. Verify desired/running/pending zero and task drain where required. Create the exact snapshot, wait boundedly, verify available/encrypted/source identity, retain existing snapshots. Record baseline schema and rollback protection. Snapshot creation failure leaves safe zero; no name-only success. No intervening Terraform plan/refresh/apply/state writer; a stale saved plan requires fresh stage/review/authorization, never an implicit apply.

## 6. Ship saved plan only

```text
bash ops/release.sh ship WORK REVIEWED_PLAN_SHA256 REVIEWED_RECEIPT_SHA256 PROTECTED_AUTHORIZATION
```

Require an operator terminal and type `SHIP PROJECT PLAN_SHA256 RECEIPT_SHA256` only after authenticated approval and applicable maintenance gates (or their independently reviewed not-applicable reason). The script rechecks frozen inputs, artifacts, Terraform/provider version JSON, identity, guard, scan and hooks; applies **only the saved plan**, atomically creates the first-attempt marker directory before calling Terraform, and never replans/retries. A failed/unknown apply is BLOCKED: retain safe zero where required and first-attempt evidence; reconcile through separately authorized inspection/recovery. The marker also rejects another invocation with the same WORK. Do not delete it to force a retry.

Expected verdict: `APPLIED_NOT_RELEASE_COMPLETE`, not healthy or migrated. Verify exact managed application/migration revisions and image, preserving the zero baseline where applicable: `REPLACE_ME`.

## 7. Migrate exactly once

Apply this migration gate only when the release touches data/schema; otherwise retain an independently reviewed not-applicable reason and skip the migration, not its review. For applicable releases, approved baseline schema: `REPLACE_ME`; migration range: `REPLACE_ME`; exact expected invocation count: `REPLACE_ME` (not schema version). Launch only the reviewed managed revision/digest with unchanged roles, secrets, entrypoint, TLS/network and disabled debug/Exec. Capture unique task ID, bounded terminal wait, application exit 0 and exactly one result equal to the expected count. Zero/duplicate/other count fails. Unknown launch, log delay, nonzero exit or missing result does not prove rollback. Keep safe zero; no rerun, StopTask mid-DDL, history edit or improvised SQL channel. Record approved commands/result extractor and protected evidence paths: `REPLACE_ME`.

## 8. Resume, health and human smokes

Resume only after applicable migration success or the independently reviewed not-applicable reason; an image-only rolling release need not invent maintenance/resume actions. Verify exact live revision/digest, expected counts, completed deployment and debug/Exec off. **Operating lesson:** service-stable is insufficient; bounded ALB `target-in-service` **before** exact healthy-target-count gate, then approved endpoint/status. Define the equivalent platform readiness waiter if not ALB. No arbitrary sleep or mutation retry. Record exact waiter, healthy target count, endpoint/status and human functional/privacy smoke requirements: `REPLACE_ME`. Only the human owner can attest those smokes; agents never claim them or label unperformed smokes passed.

## 9. Final block, safe zero and recovery

After completed deployment plus separately recorded human smoke attestation, restore normal rollback protection; verify final revision/digest/counts/health; run diagnostic Terraform plan with explicit current image and `-detailed-exitcode`. **Exit 0/no changes only**; exit 1/2 blocks; never apply that diagnostic plan. Exact commands/evidence: `REPLACE_ME`.

When human smokes are absent, choose exactly one outcome: leave the release at **`resumed`**, or obtain separate independent review and owner authorization for a **`closed_unattested`** closeout. That closeout restores rollback protection, verifies the exact live identity and passes the same diagnostic no-op plan, but retains the **`closed_unattested`** label and outstanding human smokes. **No smoke confirmation is typed** for this path. An agent never attests human smokes or relabels this closeout as smoke-passed.

Every failed applicable post-migration/resume/final gate invokes the **preauthorized** safe-zero procedure, with incompatible-image automatic rollback still disabled: `REPLACE_ME`. Verify zero, retain applicable snapshots, phase/task IDs and protected first-attempt evidence. Unknown mutation outcome means **STOP, no retry**. Do not run rollback automatically on EXIT. Reviewed schema compatibility determines whether old-image recovery is possible; otherwise independently reviewed/authorized fix-forward or snapshot restore only, including shared-data owner, isolation and data-loss window. Recovery commands and authority: `REPLACE_ME`.

Always `set +x; set -euo pipefail; umask 077`; keep temporary source/auth 0700/0600 and clean on all exits. Plans/receipts/logs stay private outside Git; only safe verdicts/hashes/paths leave that boundary. Authenticator material never enters images, build arguments, receipts, Git or chat.

## Offline consumer test

```sh
python3 ops/tests/test_release.py
```

Uses Bash+jq, fake Terraform/cloud/build/scan, disposable synthetic Git repositories and an actual controlling PTY; no network, host installs, cloud, images or real credentials. Requires Python 3, Bash, jq and Git. A positive stage/STOP/ship, all declared negative fixtures, repeated-apply refusal and unfilled-manifest refusal must pass. Protected synthetic logs are retained in the printed external evidence directory. Adapt this test to the actual project's plan shape and adapter without weakening negative gates.
