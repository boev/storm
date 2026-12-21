#!/usr/bin/env python3
"""Offline consumer-path tests: real Bash guards + jq, invented provider and repo."""
import copy
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import termios
import time

TEMPLATES = Path(__file__).resolve().parents[1]
FIXTURES = TEMPLATES / "tests/fixtures"
EXAMPLE = json.loads((FIXTURES / "synthetic.json").read_text())
NEGATIVES = json.loads((FIXTURES / "negative.json").read_text())


def write(path, value):
    path.write_text(json.dumps(value) + "\n")
    path.chmod(0o600)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run_tty(command, phrase, env):
    master, slave = pty.openpty()

    def controlling_tty():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    process = subprocess.Popen(command, stdin=slave, stdout=slave, stderr=slave,
                               env=env, preexec_fn=controlling_tty)
    os.close(slave)
    os.write(master, (phrase + "\n").encode())
    output = bytearray()
    deadline = time.monotonic() + 20
    try:
        while True:
            if time.monotonic() > deadline:
                process.kill()
                raise AssertionError("synthetic consumer timed out")
            if select.select([master], [], [], 0.1)[0]:
                try:
                    block = os.read(master, 65536)
                except OSError:
                    break
                if not block:
                    break
                output.extend(block)
            elif process.poll() is not None:
                break
        return process.wait(timeout=2), output.decode(errors="replace")
    finally:
        os.close(master)
        if process.poll() is None:
            process.kill()
            process.wait()


class Consumer:
    def __init__(self, root, name):
        self.home = root / name
        self.home.mkdir(mode=0o700)
        self.repo = self.home / "repo"
        self.repo.mkdir()
        self.ops = self.repo / "ops"
        shutil.copytree(TEMPLATES, self.ops)
        (self.repo / "app").mkdir()
        (self.repo / "app/main.txt").write_text("synthetic source\n")
        (self.repo / "infra").mkdir()
        (self.repo / "infra/main.tf").write_text("# Invented provider; not a real backend.\n")
        (self.ops / "project-adapter.sh").write_text('#!/bin/bash\nset -euo pipefail\nexec python3 "$SYNTHETIC_DRIVER" "$@"\n')
        self.manifest = copy.deepcopy(EXAMPLE["manifest"])
        write(self.ops / "release-manifest.json", self.manifest)
        self.control = copy.deepcopy(EXAMPLE)
        self.control["identity"] = {key: copy.deepcopy(self.manifest[key]) for key in ("project", "account", "region", "backend")}
        self.control["plan"]["variables"] = {
            "release_" + key: {"value": copy.deepcopy(self.manifest[key])} for key in ("project", "account", "region", "backend")
        }
        self.control["plan"]["variables"]["release_image"] = {"value": self.control["image"]}
        self.control_path = self.home / "control.json"
        self.events_path = self.home / "events.jsonl"
        self.save()
        tools = self.home / "bin"
        tools.mkdir()
        terraform = tools / "terraform"
        terraform.write_text('#!/bin/bash\nexec python3 "$SYNTHETIC_DRIVER" terraform "$@"\n')
        terraform.chmod(0o700)
        self.env = {
            "PATH": str(tools) + os.pathsep + os.defpath,
            "HOME": str(self.home), "LANG": "C.UTF-8",
            "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
            "SYNTHETIC_CONTROL": str(self.control_path), "SYNTHETIC_EVENTS": str(self.events_path),
            "SYNTHETIC_DRIVER": str(TEMPLATES / "tests/synthetic_operator.py"),
            "TF_CLI_CONFIG_FILE": str(self.home / "unapproved.tfrc"),
            "TF_PLUGIN_CACHE_DIR": str(self.home / "unapproved-cache"),
            "TF_PLUGIN_CACHE_MAY_BREAK_DEPENDENCY_LOCK_FILE": "true",
        }
        for args in (("init", "--quiet", "--template="), ("add", "--", "app", "infra", "ops"),
                     ("-c", "user.name=Synthetic", "-c", "user.email=synthetic@example.invalid", "-c", "core.hooksPath=/dev/null", "commit", "--quiet", "-m", "synthetic fixture")):
            subprocess.run(["git", "-C", str(self.repo), *args], env=self.env, check=True, capture_output=True)
        self.sha = subprocess.check_output(["git", "-C", str(self.repo), "rev-parse", "HEAD"], env=self.env, text=True).strip()
        self.artifacts = self.home / "artifacts"
        self.artifacts.mkdir(mode=0o700)
        self.log = self.home / "consumer.log"
        self.work = None

    def git(self, *args):
        return subprocess.run(["git", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null",
                               "-C", str(self.repo), *args], env=self.env, check=True, text=True, capture_output=True)

    def commit_fixture(self, *paths):
        if paths:
            self.git("add", "--", *paths)
        self.git("-c", "user.name=Synthetic", "-c", "user.email=synthetic@example.invalid",
                 "commit", "--quiet", "-m", "synthetic fixture mutation")
        self.sha = self.git("rev-parse", "HEAD").stdout.strip()

    def save(self):
        write(self.control_path, self.control)

    def invoke(self, args, phrase, tty=True):
        command = ["bash", str(self.ops / "release.sh"), *map(str, args)]
        if tty:
            code, output = run_tty(command, phrase, self.env)
        else:
            result = subprocess.run(command, input=phrase + "\n", text=True, capture_output=True, env=self.env, timeout=20)
            code, output = result.returncode, result.stdout + result.stderr
        with self.log.open("a") as stream:
            stream.write(output)
        self.log.chmod(0o600)
        return code, output

    def stage(self):
        phrase = f"STAGE {self.manifest['project']} {self.sha} {digest(self.ops / 'release-manifest.json')}"
        code, output = self.invoke(["stage", self.sha, self.artifacts], phrase)
        directories = list(self.artifacts.glob("stage.*"))
        if directories:
            assert len(directories) == 1
            self.work = directories[0]
            assert not list(self.work.glob("private.*")), "temporary source/auth not cleaned"
        assert not any(event["action"] == "apply" for event in self.events()), "stage applied"
        return code, output

    def events(self):
        return [json.loads(line) for line in self.events_path.read_text().splitlines()] if self.events_path.exists() else []

    def authorize(self):
        self.plan_hash = digest(self.work / "plan.tfplan")
        self.receipt_hash = digest(self.work / "receipt.json")
        self.auth = self.home / "authorization.json"
        write(self.auth, {"reviewer": "synthetic-independent-reviewer", "approver": "synthetic-approver", "receipt_sha256": self.receipt_hash})

    def ship(self, tty=True):
        phrase = f"SHIP {self.manifest['project']} {self.plan_hash} {self.receipt_hash}"
        result = self.invoke(["ship", self.work, self.plan_hash, self.receipt_hash, self.auth], phrase, tty=tty)
        assert not list(self.work.glob("private.*")), "temporary source/auth not cleaned"
        return result

    def guard(self):
        plan = self.home / "guard-input.json"
        write(plan, self.control["plan"])
        result = subprocess.run(["jq", "-e", "--slurpfile", "manifest", str(self.ops / "release-manifest.json"),
                                 "--arg", "image", self.control["image"], "-f", str(self.ops / "plan-guard.jq"), str(plan)],
                                env=self.env, text=True, capture_output=True, timeout=20)
        output = result.stdout + result.stderr
        if result.returncode:
            output += "BLOCKED: plan guard (direct allowlist fixture)\n"
        self.log.write_text(output)
        self.log.chmod(0o600)
        return result.returncode, output

    def mutate(self, mutation):
        self.control["mutation"] = mutation
        change = self.control["plan"]["resource_changes"][0]["change"]
        if mutation == "wrong-account":
            self.control["identity"]["account"] = "other-synthetic-account"
        elif mutation == "wrong-backend":
            self.control["identity"]["backend"]["identity"] = "other-synthetic-state"
        elif mutation == "dirty-tree":
            (self.repo / "untracked.txt").write_text("synthetic untracked input\n")
        elif mutation in ("iam", "dns", "data"):
            resource_type = {"iam": "example_iam_role", "dns": "example_dns_record", "data": "example_database"}[mutation]
            self.control["plan"]["resource_changes"].append({"address": resource_type + ".unapproved", "type": resource_type, "mode": "managed", "change": {"actions": ["create"], "before": None, "after": {"name": "unapproved"}, "after_unknown": {}}})
        elif mutation == "delete":
            change["actions"] = ["delete"]
        elif mutation == "replacement":
            change["actions"] = ["delete", "create"]
        elif mutation == "attribute":
            change["after"]["replicas"] = 1
        elif mutation == "unknown":
            change["after_unknown"] = {"image": True}
        elif mutation == "image":
            change["after"]["image"] = "registry.invalid/unapproved@sha256:" + "3" * 64
        elif mutation == "plan-state":
            self.control["plan"]["variables"]["release_backend"]["value"]["identity"] = "other-synthetic-state"
        elif mutation == "mutated-plan":
            with (self.work / "plan.tfplan").open("a") as stream:
                stream.write("\n")
        elif mutation == "missing-plan":
            (self.work / "plan.tfplan").unlink()
        elif mutation == "missing-receipt":
            (self.work / "receipt.json").unlink()
        elif mutation == "mutated-receipt":
            with (self.work / "receipt.json").open("a") as stream:
                stream.write("\n")
        elif mutation in ("missing-review", "missing-approver", "wrong-review-binding"):
            auth = json.loads(self.auth.read_text())
            key = {"missing-review": "reviewer", "missing-approver": "approver", "wrong-review-binding": "receipt_sha256"}[mutation]
            auth[key] = "unapproved"
            write(self.auth, auth)
        elif mutation in ("allowlisted-denied", "manifest-denied", "allowlisted-data-read"):
            denied = mutation != "allowlisted-data-read"
            resource_type = "example_iam_role" if denied else "example_lookup"
            action = "create" if denied else "read"
            address = resource_type + ".explicit"
            self.control["plan"]["resource_changes"].append({
                "address": address, "type": resource_type, "mode": "managed" if denied else "data",
                "change": {"actions": [action], "before": None, "after": {"name": "unapproved"}, "after_unknown": {}}
            })
            self.manifest["allowed_resources"].append({
                "address": address, "type": resource_type, "actions": [[action]], "attributes": {"name": "unapproved"}
            })
            write(self.ops / "release-manifest.json", self.manifest)
        elif mutation == "drift":
            self.control["plan"]["resource_drift"] = [copy.deepcopy(self.control["plan"]["resource_changes"][0])]
        elif mutation == "output":
            self.control["plan"]["output_changes"] = {"unexpected": {"actions": ["update"], "before": "old", "after": "new"}}
        elif mutation == "deferred":
            self.control["plan"]["deferred_changes"] = [{"reason": "unknown", "resource_change": copy.deepcopy(self.control["plan"]["resource_changes"][0])}]
        elif mutation == "previous-address":
            self.control["plan"]["resource_changes"][0]["previous_address"] = "example_service.previous"
        elif mutation == "importing":
            change["importing"] = {"id": "synthetic-import"}
        elif mutation in ("incomplete", "unapplyable", "errored"):
            key, value = {"incomplete": ("complete", False), "unapplyable": ("applyable", False), "errored": ("errored", True)}[mutation]
            self.control["plan"][key] = value
        elif mutation == "head-mismatch":
            self.sha = "f" * 40
        elif mutation == "source-symlink":
            (self.repo / "app/linked.txt").symlink_to("main.txt")
            self.commit_fixture("app/linked.txt")
        elif mutation == "source-gitlink":
            (self.repo / "app/linked").mkdir()
            self.git("update-index", "--add", "--cacheinfo", f"160000,{self.sha},app/linked")
            self.commit_fixture()
        elif mutation == "mutable-image":
            self.control["image"] = "registry.invalid/synthetic/app:latest"
        elif mutation == "zero-image":
            self.control["image"] = "registry.invalid/synthetic/app@sha256:" + "0" * 64
        elif mutation == "artifact-mode":
            self.artifacts.chmod(0o755)
        elif mutation == "artifact-inside":
            self.artifacts = self.repo / "artifacts"
            self.artifacts.mkdir(mode=0o700)
        elif mutation == "changed-manifest":
            self.manifest["source_paths"].append("infra")
            write(self.ops / "release-manifest.json", self.manifest)
            self.git("update-index", "--assume-unchanged", "ops/release-manifest.json")
        elif mutation == "changed-adapter":
            with (self.ops / "project-adapter.sh").open("a") as stream:
                stream.write("# changed synthetic adapter\n")
            self.git("update-index", "--assume-unchanged", "ops/project-adapter.sh")
        elif mutation == "terraform-version":
            self.control["terraform"]["terraform_version"] = "1.13.6"
        elif mutation == "provider-version":
            self.control["terraform"]["provider_selections"]["example.invalid/test/example"] = "1.0.1"
        elif mutation == "missing-provider-selections":
            del self.control["terraform"]["provider_selections"]
        elif mutation == "marker-symlink":
            (self.work / "apply.started").symlink_to(self.home / "marker-target")
        elif mutation.startswith("missing-") and "-key:" in mutation:
            kind, key = mutation.split("-key:", 1)
            target = {
                "missing-plan": self.control["plan"], "missing-change": change,
                "missing-resource": self.control["plan"]["resource_changes"][0],
                "missing-variable": self.control["plan"]["variables"], "missing-manifest": self.manifest,
            }[kind]
            del target[key]
            if kind == "missing-manifest":
                write(self.ops / "release-manifest.json", self.manifest)
        elif mutation not in ("scan-fail", "scan-image", "scan-incomplete", "no-tty", "maintenance", "apply-fail"):
            raise AssertionError("unknown fixture mutation")
        self.save()


def main():
    for tool in ("bash", "jq", "git"):
        if not shutil.which(tool):
            raise SystemExit("BLOCKED: missing offline test prerequisite: " + tool)
    root = Path(tempfile.mkdtemp(prefix="release-guard-tests-"))
    root.chmod(0o700)
    print("evidence=" + str(root), flush=True)
    current = "positive-stage-ship"
    try:
        positive = Consumer(root, current)
        code, output = positive.stage()
        assert code == 0 and "READY_FOR_INDEPENDENT_REVIEW" in output, "filled synthetic stage failed"
        positive.authorize()
        for path in positive.work.iterdir():
            assert path.stat().st_mode & 0o777 == 0o600, "unsafe artifact mode"
        code, output = positive.ship()
        assert code == 0 and "APPLIED_NOT_RELEASE_COMPLETE" in output, "filled synthetic ship failed"
        assert [event["action"] for event in positive.events()] == ["version", "plan", "show", "version", "show", "apply"]
        assert json.loads((positive.work / "receipt.json").read_text())["terraform_version"] == positive.control["terraform"]
        assert (positive.work / "apply.started").is_dir()
        assert (positive.work / "apply.started").stat().st_mode & 0o777 == 0o700
        code, output = positive.ship()
        assert code != 0 and "apply attempt already recorded" in output
        assert sum(event["action"] == "apply" for event in positive.events()) == 1
        print("PASS filled synthetic stage -> STOP -> reviewed/authorized saved-plan ship; repeat blocked", flush=True)
        for fixture in NEGATIVES:
            current = fixture["name"]
            consumer = Consumer(root, current)
            if fixture["phase"] == "ship":
                code, output = consumer.stage()
                assert code == 0, "negative setup stage failed"
                consumer.authorize()
            consumer.mutate(fixture["mutation"])
            if fixture["phase"] == "stage":
                code, output = consumer.stage()
            elif fixture["phase"] == "guard":
                code, output = consumer.guard()
            else:
                code, output = consumer.ship(tty=fixture["mutation"] != "no-tty")
            assert code != 0 and fixture["expected"] in output, "wrong rejection or unexpectedly accepted"
            applies = sum(event["action"] == "apply" for event in consumer.events())
            assert applies == (1 if fixture["mutation"] == "apply-fail" else 0), "unexpected apply count"
            if fixture["mutation"] == "apply-fail":
                code, output = consumer.ship()
                assert code != 0 and "apply attempt already recorded" in output
                assert sum(event["action"] == "apply" for event in consumer.events()) == 1
            if fixture["mutation"] == "marker-symlink":
                assert not (consumer.home / "marker-target").exists(), "apply marker followed a symlink"
            print("PASS rejected " + current, flush=True)
        current = "unfilled-manifest"
        consumer = Consumer(root, current)
        shutil.copyfile(TEMPLATES / "release-manifest.json", consumer.ops / "release-manifest.json")
        code, output = consumer.stage()
        assert code != 0 and "manifest incomplete" in output
        print(f"PASS unfilled placeholders refuse execution\nPASS release-guard: 1 positive consumer smoke + {len(NEGATIVES)} negative fixtures + placeholder refusal", flush=True)
    except Exception as error:
        print(f"FAIL {current}: {error}; logs={root / current / 'consumer.log'}", flush=True)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
