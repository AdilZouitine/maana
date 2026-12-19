"""Public regression cases only. All verdicts and stack histories are synthetic."""

import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

from scripts import gate


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/gate.py"
JOBS = "check test coverage mutants bench e2e security release".split()
BASE = "a" * 40
HEAD = "b" * 40


def invoke(*args, needs="", cwd=ROOT):
    return subprocess.run(
        [sys.executable, "-I", SCRIPT, *args], cwd=cwd,
        env={**os.environ, "NEEDS": needs}, capture_output=True, text=True,
    )


class PublicGate(unittest.TestCase):
    def test_only_all_success_passes(self):
        # Exhaust the Boolean abstraction and each concrete failure separately.
        for states in itertools.product((False, True), repeat=len(JOBS)):
            needs = {job: {"result": "success" if ok else "failure"}
                     for job, ok in zip(JOBS, states)}
            if all(states):
                self.assertEqual(invoke("public", needs=json.dumps(needs)).returncode, 0)
            else:
                with self.assertRaisesRegex(ValueError, "failure"):
                    gate.public(needs)
        for job in JOBS:
            for outcome in ("cancelled", "skipped", "pending", None, True, 1, []):
                with self.assertRaisesRegex(ValueError, job):
                    gate.public({**needs, job: {"result": outcome}})
            with self.assertRaisesRegex(ValueError, job):
                gate.public({k: v for k, v in needs.items() if k != job})

    def test_cancelled_and_malformed_inputs(self):
        needs = {job: {"result": "success"} for job in JOBS}
        needs["coverage"]["result"] = "cancelled"
        for raw, reason in [
            (json.dumps(needs), "coverage: cancelled"),
            ('{"check":{},"check":{}}', "duplicate key"),
            ("", "invalid JSON"), ("null", "expected object"), ("{}", "missing"),
        ]:
            run = invoke("public", needs=raw)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn(reason, run.stderr)

    def test_aggregate_observes_every_required_job(self):
        workflow = (ROOT / ".github/workflows/pr.yml").read_text()
        block = re.split(r"^  [\w-]+:", workflow.split("\n  required:\n")[1],
                         maxsplit=1, flags=re.M)[0]
        jobs = re.search(r"needs:\s*\[([^\]]+)\]", block).group(1)
        self.assertCountEqual([item.strip() for item in jobs.split(",")], JOBS)
        self.assertIn("always()", block)
        self.assertIn("tojson(needs)", block.lower())
        self.assertIn("scripts/gate.py public", block)


class LandGate(unittest.TestCase):
    def test_review_truth_table(self):
        good = dict(base=BASE, head=HEAD, result="success")
        cases = [good, None, {}, dict(good, base=HEAD), dict(good, head=BASE),
                 dict(good, result="cancelled"), dict(good, result="failure")]
        for public, formal in itertools.product(cases, repeat=2):
            records = {"required": public, "mana/formal-review": formal}
            if public == formal == good:
                gate.land(BASE, HEAD, records)
            else:
                with self.assertRaises(ValueError):
                    gate.land(BASE, HEAD, records)

    def test_stale_review_refuses_land(self):
        with tempfile.TemporaryDirectory() as work:
            snapshot = Path(work) / "synthetic.json"
            good = dict(base=BASE, head=HEAD, result="success")
            snapshot.write_text(json.dumps({"required": good, "mana/formal-review": good}))
            valid = invoke("land", BASE, HEAD, snapshot)
            self.assertEqual(valid.returncode, 0, valid.stderr)
            for field in ("head", "base"):
                stale = dict(good, **{field: "c" * 40})
                snapshot.write_text(json.dumps({"required": good, "mana/formal-review": stale}))
                run = invoke("land", BASE, HEAD, snapshot)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(f"mana/formal-review: stale {field}", run.stderr)


class StackDiff(unittest.TestCase):
    def test_event_pair_skips_lower_patch_and_merge_base_noise(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=fixture", "-c", "user.email=a@example.invalid",
                     "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args],
                    cwd=repo, text=True,
                ).strip()

            def commit(name):
                (repo / name).write_text(name + "\n")
                git("add", name)
                git("commit", "-qm", name)
                return git("rev-parse", "HEAD")

            git("init", "-q")
            initial = commit("main")
            base = commit("lower")
            # A rewritten head can contain the same lower tree on another parent.
            git("checkout", "-q", "--detach", initial)
            git("checkout", base, "--", "lower")
            head = commit("upper")
            patch = invoke("diff", base, head, cwd=repo)
            self.assertEqual(patch.returncode, 0, patch.stderr)
            self.assertIn("+upper", patch.stdout)
            self.assertNotIn("lower", patch.stdout)
            self.assertIn("+lower", invoke("diff", initial, head, cwd=repo).stdout)
            for before, after, reason in [
                (initial, base, "checkout"), (base[:7], head, "SHA"),
                ("d" * 40, head, "commit"), (head, head, "identical"),
            ]:
                bad = invoke("diff", before, after, cwd=repo)
                self.assertNotEqual(bad.returncode, 0)
                self.assertIn(reason, bad.stderr)
