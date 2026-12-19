"""Fail closed on additions requiring a new trust review."""
import re
import subprocess
import unittest
from pathlib import Path


def audit(text):
    if not re.search(r"^permissions:\n  contents: read\njobs:|^permissions:\n  contents: read\nenv:", text, re.M):
        raise ValueError("unexpected permissions")
    for term in ("pull_request_target", "secrets", "write:", "upload-artifact",
                 "actions/cache", "gh release", "cargo publish", "id-token"):
        if term in text.lower():
            raise ValueError("disallowed operation: " + term)
    for action in re.findall(r"uses:\s*(\S+)", text):
        if not re.fullmatch(r"(actions/checkout|taiki-e/install-action)@[0-9a-f]{40}|\./\.github/workflows/(bench|release)\.yml", action):
            raise ValueError("unreviewed action")
    if text.count("actions/checkout@") != text.count("persist-credentials: false"):
        raise ValueError("persisted credentials")


class WorkflowTests(unittest.TestCase):
    def test_public_jobs(self):
        for file in Path(".github/workflows").glob("*.yml"):
            text = file.read_text()
            audit(text)
            for injection in ("secrets", "actions/cache", "upload-artifact", "cargo publish"):
                with self.assertRaisesRegex(ValueError, injection):
                    audit(text + "\n" + injection)
            with self.assertRaisesRegex(ValueError, "persisted credentials"):
                audit(text.replace("persist-credentials: false", "persist-credentials: true"))

    def test_private_artifacts(self):
        names = subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0")
        for path in names:
            self.assertNotRegex(path.lower(), r"\.(lean|olean|tla|tlaps|log|pem|key)$|(^|/)(proofs?|private|\.env)(/|$)")
