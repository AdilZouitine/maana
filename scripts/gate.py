"""Public Actions aggregation, exact stack diff, and offline maintainer decision."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys


JOBS = ("check", "test", "coverage", "mutants", "bench", "e2e", "security", "release")
REVIEWS = ("required", "mana/formal-review")


def parse(raw):
    def unique(pairs):
        obj = {}
        for key, value in pairs:
            if key in obj:
                raise ValueError("duplicate key")
            obj[key] = value
        return obj

    try:
        return json.loads(raw, object_pairs_hook=unique)
    except json.JSONDecodeError as error:
        raise ValueError("invalid JSON") from error


def require_keys(obj, names):
    if not isinstance(obj, dict):
        raise ValueError("expected object")
    missing = set(names) - obj.keys()
    if missing:
        raise ValueError("missing " + ", ".join(sorted(missing)))
    if obj.keys() != set(names):
        raise ValueError("unexpected key")


def success(name, record):
    if not isinstance(record, dict):
        raise ValueError(f"{name}: malformed result")
    result = record.get("result")
    if result != "success":
        reason = result if result in ("failure", "cancelled", "skipped") else "unknown"
        raise ValueError(f"{name}: {reason}")


def public(needs):
    require_keys(needs, JOBS)
    for job in JOBS:
        success(job, needs[job])


def validate_pair(base, head):
    for sha in (base, head):
        if not re.fullmatch("[0-9a-f]{40}", sha) or sha == "0" * 40:
            raise ValueError("expected full nonzero Git commit SHA")
    if base == head:
        raise ValueError("identical base and head")


def land(base, head, records):
    validate_pair(base, head)
    require_keys(records, REVIEWS)
    for name in REVIEWS:
        record = records[name]
        success(name, record)
        require_keys(record, ("base", "head", "result"))
        if record["base"] != base:
            raise ValueError(f"{name}: stale base")
        if record["head"] != head:
            raise ValueError(f"{name}: stale head")


def diff(base, head):
    validate_pair(base, head)
    git = ["git", "--no-replace-objects"]
    for sha in (base, head):
        obj = subprocess.run(git + ["cat-file", "-t", sha], capture_output=True)
        if obj.returncode or obj.stdout.strip() != b"commit":
            raise ValueError(f"unavailable commit {sha}")
    if subprocess.check_output(git + ["rev-parse", "HEAD"]).decode().strip() != head:
        raise ValueError("checkout does not match PR head")
    subprocess.run(git + ["diff", "--no-ext-diff", "--no-textconv", "--no-color",
                          "--no-renames", base, head, "--"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("public", help="aggregate the NEEDS environment variable")
    for name in ("diff", "land"):
        operation = commands.add_parser(name)
        operation.add_argument("base")
        operation.add_argument("head")
        if name == "land":
            operation.add_argument("decision", type=Path)
    args = parser.parse_args()
    if args.command == "public":
        public(parse(os.environ.get("NEEDS", "")))
    elif args.command == "diff":
        diff(args.base, args.head)
    elif args.command == "land":
        land(args.base, args.head, parse(args.decision.read_text(encoding="utf-8")))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"gate blocked: {error}")
