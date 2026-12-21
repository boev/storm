# jq -e --slurpfile manifest release-manifest.json --arg image IMMUTABLE_IMAGE -f plan-guard.jq plan.json
# Exact top-level after-values intentionally require project-specific review for nested contracts.
def denied: test("iam|policy|role|dns|route53|database|(^|_)db(_|$)|rds|storage|bucket|(^|_)s3(_|$)|sql|kms|secret|vault|disk|volume|table"; "i");
def unknown: any(..; . == true);
def permit($m):
  . as $r
  | [$m.allowed_resources[] | select(.address == $r.address and .type == $r.type)] as $rules
  | ($rules | length == 1)
    and .mode == "managed" and (.type | denied | not)
    and (.change.actions as $a | any($rules[0].actions[]; . == $a))
    and (.change.actions | index("delete") == null)
    and (.change | has("before") and has("after") and has("after_unknown"))
    and (.change.before | . == null or type == "object")
    and (.change.after | type == "object")
    and (.change.after_unknown | type == "object" and (unknown | not))
    and (((.change.before | if . == null then {} else . end | keys) + (.change.after | keys) | unique) as $keys
      | all($keys[]; . as $key
        | if (($r.change.before | if . == null then {} else . end) | has($key)) == ($r.change.after | has($key))
            and $r.change.before[$key] == $r.change.after[$key] then true
          else ($rules[0].attributes | has($key))
            and ($r.change.after | has($key))
            and $r.change.after[$key] == (if $rules[0].attributes[$key] == "$IMAGE" then $image else $rules[0].attributes[$key] end)
          end));
$manifest[0] as $m
| .format_version == "1.2" and .errored == false and .applyable == true and .complete == true
and .variables.release_project.value == $m.project
and .variables.release_account.value == $m.account
and .variables.release_region.value == $m.region
and .variables.release_backend.value == $m.backend
and .variables.release_image.value == $image
and (.resource_drift | type == "array" and length == 0)
and (.deferred_changes | type == "array" and length == 0)
and (.resource_changes | type == "array" and length > 0
  and (map(.address) | length == (unique | length))
  and all(.[]; type == "object" and has("address") and has("type") and has("mode") and has("change")
    and (.address | type == "string" and length > 0) and (.type | type == "string" and length > 0)
    and .previous_address == null and .generated_config == null
    and (.change | type == "object" and has("actions") and has("before") and has("after") and has("after_unknown")
      and .importing == null and .generated_config == null
      and (.before | . == null or type == "object") and (.after | type == "object")
      and (.after_unknown | type == "object" and (unknown | not)))
    and (if .change.actions == ["no-op"] then .mode == "managed" else permit($m) end))
  and any(.[]; . as $r | .change.actions != ["no-op"]
    and any($m.allowed_resources[]; .address == $r.address
      and any(.attributes | to_entries[]; .value == "$IMAGE" and $r.change.after[.key] == $image))))
and (.output_changes | type == "object" and all(.[]; .actions == ["no-op"]))
