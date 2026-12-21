# Structural counterpart of release-manifest.schema.json; also enforce policy invariants.
def identity: type == "string" and length > 0 and (test("REPLACE_ME|[\\r\\n\\t<>]") | not);
def path: identity and test("^[A-Za-z0-9_][A-Za-z0-9_./-]*$") and (test("(^|/)\\.\\.?(/|$)|//|/$") | not);
def denied: test("iam|policy|role|dns|route53|database|(^|_)db(_|$)|rds|storage|bucket|(^|_)s3(_|$)|sql|kms|secret|vault|disk|volume|table"; "i");
type == "object"
and keys == ["account","adapter","allowed_resources","backend","project","region","schema_version","source_paths","terraform_dir"]
and .schema_version == 1
and (.project | identity) and (.account | identity) and (.region | identity)
and (.backend | type == "object" and keys == ["identity","type","workspace"] and all(.[]; identity))
and (.source_paths | type == "array" and length > 0 and length == (unique | length) and all(.[]; path))
and (.terraform_dir | path) and (.adapter | path)
and (.allowed_resources | type == "array" and length > 0
  and (map(.address) | length == (unique | length))
  and all(.[]; type == "object" and keys == ["actions","address","attributes","type"]
    and (.address | identity) and (.type | identity and (denied | not))
    and (.actions | type == "array" and length > 0 and length == (unique | length) and all(.[]; . == ["create"] or . == ["update"]))
    and (.attributes | type == "object" and length > 0))
  and any(.[]; any(.attributes[]; . == "$IMAGE")))
and (all(.. | strings; test("REPLACE_ME") | not))
