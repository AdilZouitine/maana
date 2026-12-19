"""Exercise real tools against disposable subjects outside the product workspace."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.parse import parse_qs, unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1] / "tools" / "smoke"
NIGHTLY = "+nightly-2026-05-01"


def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, timeout=900, **kwargs)


def postgres():
    url = urlsplit(os.environ["DATABASE_URL"])
    if url.scheme not in {"postgres", "postgresql"} or len(url.path) < 2:
        raise ValueError("expected PostgreSQL test database URL")
    env = dict(os.environ, PGDATABASE=unquote(url.path[1:]), PGCONNECT_TIMEOUT="5")
    for field, value in (
        ("PGUSER", url.username),
        ("PGPASSWORD", url.password),
        ("PGHOST", url.hostname),
        ("PGPORT", url.port),
    ):
        if value is not None:
            env[field] = unquote(str(value))
    for key, values in parse_qs(url.query, strict_parsing=True).items():
        if key not in {"host", "sslmode"} or len(values) != 1:
            raise ValueError("unsupported test database URL option")
        env["PG" + key.upper()] = values[0]
    sql = """
        BEGIN;
        CREATE TEMP TABLE probe(id int PRIMARY KEY);
        INSERT INTO probe VALUES (1);
        DO $$ BEGIN
          BEGIN
            INSERT INTO probe VALUES (1);
            RAISE EXCEPTION 'expected unique violation';
          EXCEPTION WHEN unique_violation THEN NULL;
          END;
          IF (SELECT count(*) FROM probe) <> 1 THEN
            RAISE EXCEPTION 'failed to roll back duplicate insert';
          END IF;
        END $$;
        ROLLBACK;
    """
    run("psql", "-Xw", "-v", "ON_ERROR_STOP=1", env=env, input=sql, text=True)


def fuzz():
    with tempfile.TemporaryDirectory() as output:
        run(
            "cargo",
            NIGHTLY,
            "fuzz",
            "run",
            "sign",
            output,
            "corpus",
            "--",
            "-runs=1000",
            "-seed=8",
            "-max_len=32",
        )


def codspeed():
    run(
        "cargo",
        "codspeed",
        "build",
        "--locked",
        "--features",
        "divan",
        "--bench",
        "count",
        "-m",
        "simulation",
    )
    result = run(
        "cargo",
        "codspeed",
        "run",
        "-m",
        "simulation",
        "--bench",
        "count",
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    print(result.stdout)
    for size in (100, 1000, 10000):
        if f"count[{size}]" not in result.stdout:
            raise SystemExit(f"missing synthetic benchmark size {size}")


def mutants():
    run(
        "cargo",
        "mutants",
        "--gitignore",
        "true",
        "--cargo-arg=--locked",
        "--timeout",
        "60",
    )
    if not (ROOT / "mutants.out/caught.txt").read_text().strip():
        raise SystemExit("no synthetic mutant caught")


COMMANDS = {
    "postgres": postgres,
    "fuzz": fuzz,
    "codspeed": codspeed,
    "mutants": mutants,
    "coverage": lambda: run(
        "cargo", "llvm-cov", "--locked", "--fail-under-lines", "100", "--test", "sign"
    ),
    "test": lambda: run("cargo", "test", "--locked", "--features", "proptest,loom"),
    "loom": lambda: run(
        "cargo", "test", "--locked", "--features", "loom", "--test", "interleaving"
    ),
    "miri": lambda: run("cargo", NIGHTLY, "miri", "test", "--locked", "--test", "sign"),
}
GROUPS = {
    "nightly": ["hypothesis", "loom", "miri", "fuzz"],
    "e2e": ["postgres", "terminal", "mcp"],
    "bench": ["codspeed"],
}
PYTHON = ["terminal", "mcp", "hypothesis"]

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=[*COMMANDS, *GROUPS, *PYTHON])
    target = parser.parse_args().command
    for name in GROUPS.get(target, [target]):
        print(f"Synthetic smoke only — {name}", flush=True)
        if name in PYTHON:
            run(
                "uv", "run", "--locked", "python", "exercise.py", f"Session.test_{name}"
            )
        else:
            COMMANDS[name]()
