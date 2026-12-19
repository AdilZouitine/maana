import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts import policy


class Policy(unittest.TestCase):
    def test_strictest_coverage_and_union(self):
        data = "SF:a.rs\nDA:1,0\nDA:2,1\nend_of_record\nSF:a.rs\nDA:2,0\n"
        hits = policy.lcov(data)
        self.assertEqual(hits, {("a.rs", 1): False, ("a.rs", 2): True})
        hits.update({("a.rs", i): True for i in range(3, 101)})
        policy.coverage(hits, {"a.rs": "parser"}, set())
        for domain, new in [("parser", {("a.rs", 1)}), ("core", set())]:
            with self.assertRaisesRegex(ValueError, "100%"):
                policy.coverage(hits, {"a.rs": domain}, new)
        with self.assertRaisesRegex(ValueError, "no coverage"):
            policy.coverage({}, {"a.rs": "infra"}, set())

    def test_mutants(self):
        rows = [("a", "CaughtMutant")] * 99
        policy.mutations(rows + [("a", "Unviable")], {"a": "core"}, True)
        with self.assertRaisesRegex(ValueError, "critical survivor"):
            policy.mutations(rows + [("a", "MissedMutant")], {"a": "core"}, True)
        with self.assertRaisesRegex(ValueError, "rerun"):
            policy.mutations([("a", "Timeout")], {"a": "infra"}, False)
        with self.assertRaisesRegex(ValueError, "90%"):
            policy.mutations([("a", "MissedMutant")], {"a": "infra"}, False)

    def test_benchmark(self):
        for kind, warn, block in [("cpu", 102, 105), ("rss", 105, 110), ("wall", 105, 110)]:
            self.assertEqual(policy.performance(kind, [100]*19, block), "informative")
            self.assertEqual(policy.performance(kind, [100]*20, warn), "warn")
            self.assertEqual(policy.performance(kind, [100]*20, block), "block")

    def test_unregistered_and_missing_bench(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            module = root / "crates/mana-core/src/new.rs"
            module.parent.mkdir(parents=True)
            module.write_text("pub fn added() {}")
            with self.assertRaisesRegex(ValueError, "unregistered"):
                policy.registry(root, {})
            entry = {"domain": "core"}
            for field in ("test", "contract", "fixture"):
                (root / field).write_text("sample")
                entry[field] = field
            with self.assertRaisesRegex(ValueError, "benchmark"):
                policy.registry(root, {str(module.relative_to(root)): entry})

    def test_real_defects(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text('[package]\nname="probe"\nversion="0.1.0"\nedition="2024"')
            def rejected(cmd, reason):
                run = subprocess.run(cmd, cwd=root, text=True, capture_output=True)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(reason, run.stdout + run.stderr)
            source = root / "src/lib.rs"
            source.write_text("pub fn bad() { let unused = 1; }")
            rejected(["cargo", "clippy", "--offline", "--", "-Dwarnings"], "unused variable")
            source.write_text('#[test] fn red() { panic!("deliberate failing test"); }')
            rejected(["cargo", "test", "--offline"], "deliberate failing test")
