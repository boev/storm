#!/usr/bin/env python3
"""Invented local provider/adapter for tests only; never contacts a network."""
import hashlib
import json
import os
from pathlib import Path
import sys


def write(path, value):
    target = Path(path)
    target.write_text(json.dumps(value, sort_keys=True) + "\n")
    target.chmod(0o600)


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    control = json.loads(Path(os.environ["SYNTHETIC_CONTROL"]).read_text())
    mode, *args = sys.argv[1:]
    if mode == "terraform":
        assert not any(key in os.environ for key in ("TF_CLI_CONFIG_FILE", "TF_PLUGIN_CACHE_DIR", "TF_PLUGIN_CACHE_MAY_BREAK_DEPENDENCY_LOCK_FILE"))
        assert args.pop(0).startswith("-chdir=")
        action = args.pop(0)
        with Path(os.environ["SYNTHETIC_EVENTS"]).open("a") as stream:
            stream.write(json.dumps({"action": action, "args": args}) + "\n")
        if action == "version":
            assert args == ["-json"]
            print(json.dumps(control["terraform"]))
        elif action == "plan":
            assert args[:2] == ["-input=false", "-lock-timeout=5m"]
            for key in ("project", "account", "region", "image"):
                expected = control["image"] if key == "image" else control["manifest"][key]
                assert os.environ["TF_VAR_release_" + key] == expected
            write(next(value[5:] for value in args if value.startswith("-out=")), control["plan"])
        elif action == "show":
            assert args[0] == "-json" and len(args) == 2
            print(Path(args[1]).read_text())
        elif action == "apply":
            assert len(args) == 3 and args[:2] == ["-input=false", "-lock-timeout=5m"]
            assert Path(args[2]).name == "plan.tfplan"
            assert json.loads(Path(args[2]).read_text()) == control["plan"]
            if control.get("mutation") == "apply-fail":
                return 42
        else:
            raise AssertionError("unexpected Terraform command")
    elif mode == "identity":
        print(json.dumps(control["identity"]))
    elif mode == "build":
        source, work = map(Path, args)
        assert (source / "app/main.txt").read_text() == "synthetic source\n"
        assert sorted(p.relative_to(source).as_posix() for p in source.rglob("*") if p.is_file()) == ["app/main.txt"]
        auth = Path(os.environ["DOCKER_CONFIG"])
        assert auth.stat().st_mode & 0o777 == 0o700
        write(auth / "config.json", {"synthetic": True})
        write(work / "build.json", {"image": control["image"]})
        write(work / "inventory.json", {"synthetic_component": "1.0.0", "source_sha256": digest(source / "app/main.txt")})
    elif mode == "scan":
        image, destination = args
        counts = dict.fromkeys(("CRITICAL", "HIGH", "MEDIUM", "LOW", "INFORMATIONAL", "UNDEFINED"), 0)
        if control.get("mutation") == "scan-fail":
            counts["HIGH"] = 1
        if control.get("mutation") == "scan-image":
            image = "registry.invalid/unapproved@sha256:" + "3" * 64
        status = "IN_PROGRESS" if control.get("mutation") == "scan-incomplete" else "COMPLETE"
        write(destination, {"image": image, "status": status, "findings": counts})
    elif mode == "verify-approval":
        receipt, authorization = args
        auth = json.loads(Path(authorization).read_text())
        # Synthetic evidence only. Production must authenticate against an external trust root.
        assert auth["reviewer"] == "synthetic-independent-reviewer"
        assert auth["approver"] == "synthetic-approver"
        assert auth["receipt_sha256"] == digest(receipt)
    elif mode == "pre-ship":
        assert control.get("mutation") != "maintenance"
    else:
        raise AssertionError("unexpected adapter command")
    return 0


if __name__ == "__main__":
    sys.exit(main())
