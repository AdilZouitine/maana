"""Public V11 regression cases, isolated from the product workspace."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class ArchitectureTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.write("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\nresolver = "3"')
        for side in ("core", "cli", "server"):
            self.package("mana-" + side)
        self.write("crates/mana-server/src/lib.rs", """
            mod application {}
            mod adapters {
                mod postgres {}
                mod http { use crate::application; }
            }
        """)

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def package(self, name, deps=""):
        self.write(f"crates/{name}/Cargo.toml",
                   f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n[dependencies]\n{deps}')
        self.write(f"crates/{name}/src/lib.rs", "")

    def check(self, reason=None):
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.root, check=True)
        result = subprocess.run([sys.executable, "scripts/architecture.py", str(self.root)],
                                text=True, capture_output=True)
        if reason:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(reason, result.stderr)
        else:
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_allowed_and_cycle(self):
        self.write("crates/mana-core/src/lib.rs", '''
            mod a { use crate::b; }
            mod b { use crate::a; }
            // use std::fs;
            const DOC: &str = r#"use sqlx::Pool;"#;
        ''')
        self.check()

    def test_transitive_renamed_runtime_dependency(self):
        self.package("mana-core", 'util = {path="../util"}')
        self.package("util", 'db = {package="sqlx",path="../sqlx"}')
        self.package("sqlx")
        self.check("mana-core -> util -> sqlx")

    def test_direct_opposite_binary(self):
        self.package("mana-cli", 'remote = {package="mana-server",path="../mana-server"}')
        self.check("mana-cli -> mana-server")

    def test_nested_import(self):
        self.write("crates/mana-core/src/lib.rs", "use std::{fmt, fs::{self as files}};")
        self.check("mana-core -> std::fs")

    def test_intragroup(self):
        self.write("crates/mana-server/src/lib.rs", "mod adapters { mod postgres { pub fn query() {} } mod http; }")
        self.write("crates/mana-server/src/adapters/http.rs",
                   "fn f() { super::postgres::query(); }")
        self.check("mana-server::adapters::http -> mana-server::adapters::postgres")

    def test_transitive_module(self):
        self.write("crates/mana-cli/src/lib.rs", """
            mod application;
            mod helper;
            mod adapters { pub mod http { pub struct Client; } }
        """)
        self.write("crates/mana-cli/src/application.rs", "use crate::helper::Client;")
        self.write("crates/mana-cli/src/helper.rs", "pub use crate::adapters::http::Client;")
        self.check("mana-cli::application -> mana-cli::helper -> mana-cli::adapters::http")

    def test_inline_application(self):
        self.write("crates/mana-server/src/lib.rs", "mod application { use ::axum::Router; }")
        self.check("mana-server::application -> axum")

    def test_parse_failure(self):
        self.write("crates/mana-core/src/lib.rs", "mod {")
        self.check("lib.rs")
