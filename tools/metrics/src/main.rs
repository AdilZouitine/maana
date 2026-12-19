#![forbid(unsafe_code)]
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Domain {
    Core,
    Privacy,
    Sync,
    Parser,
    Infra,
}

impl Domain {
    fn minimum(self) -> u128 {
        match self {
            Self::Core | Self::Privacy | Self::Sync => 100,
            Self::Parser => 98,
            Self::Infra => 90,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    domain: Domain,
    test: PathBuf,
    contract: PathBuf,
    fixture: PathBuf,
    benchmark: PathBuf,
}
type Domains = BTreeMap<PathBuf, Domain>;

const EMPTY: [(&str, &str); 3] = [
    (
        "crates/maana-core/src/lib.rs",
        "//! Domain and consumer-defined ports.",
    ),
    ("crates/maana-cli/src/main.rs", "fn main() {}"),
    ("crates/maana-server/src/main.rs", "fn main() {}"),
];

fn sources(root: &Path, dir: &Path, all: &mut Vec<PathBuf>) -> Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        let kind = item.file_type()?;
        ensure!(
            !kind.is_symlink(),
            "symlink in source tree: {}",
            path.display()
        );
        if kind.is_dir() {
            sources(root, &path, all)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix(root)?;
            let content = fs::read_to_string(&path)?;
            if !EMPTY
                .iter()
                .any(|(file, body)| relative == Path::new(file) && content.trim() == *body)
            {
                all.push(relative.to_owned());
            }
        }
    }
    Ok(())
}

fn registry(root: &Path) -> Result<Domains> {
    let mut targets: BTreeMap<PathBuf, Target> =
        serde_json::from_slice(&fs::read(root.join("scripts/targets.json"))?)
            .context("invalid target registry")?;
    let mut files = Vec::new();
    for (entry, _) in EMPTY {
        let path = root.join(entry);
        ensure!(path.is_file(), "missing entry point {entry}");
        sources(root, path.parent().context("missing src")?, &mut files)?;
    }
    let mut domains = Domains::new();
    for file in files {
        let target = targets
            .remove(&file)
            .with_context(|| format!("unregistered source {}", file.display()))?;
        ensure!(
            !file.starts_with("crates/maana-core/") || target.domain == Domain::Core,
            "invalid core domain"
        );
        for (field, path) in [
            ("test", target.test),
            ("contract", target.contract),
            ("fixture", target.fixture),
            ("benchmark", target.benchmark),
        ] {
            let evidence = root
                .join(path)
                .canonicalize()
                .with_context(|| format!("{} missing {field}", file.display()))?;
            ensure!(
                evidence.starts_with(root) && evidence.is_file() && evidence.metadata()?.len() > 0,
                "invalid {field} for {}",
                file.display()
            );
        }
        domains.insert(file, target.domain);
    }
    ensure!(
        targets.is_empty(),
        "stale registry entries: {:?}",
        targets.keys()
    );
    Ok(domains)
}

#[derive(Default)]
struct Score {
    passed: u128,
    total: u128,
}
impl Score {
    fn add(&mut self, pass: bool) {
        self.total += 1;
        self.passed += u128::from(pass);
    }
    fn require(&self, label: &str, min: u128) -> Result<()> {
        ensure!(self.total > 0, "no evidence for {label}");
        ensure!(
            self.passed * 100 >= min * self.total,
            "{label} below {min}% ({}/{})",
            self.passed,
            self.total
        );
        Ok(())
    }
}

type Lines = BTreeMap<PathBuf, BTreeMap<u64, bool>>;
fn coverage(root: &Path, domains: &Domains, data: &str, diff: &str) -> Result<()> {
    let mut files = Lines::new();
    let mut current = None;
    for row in data.lines() {
        if let Some(path) = row.strip_prefix("SF:") {
            let file = Path::new(path);
            current = Some(
                files
                    .entry(file.strip_prefix(root).unwrap_or(file).to_owned())
                    .or_default(),
            );
        } else if let Some(fields) = row.strip_prefix("DA:") {
            let mut parts = fields.split(',');
            let line = parts.next().context("missing line")?.parse()?;
            let hit = parts.next().context("missing hits")?.parse::<u64>()? > 0;
            *current
                .as_deref_mut()
                .context("missing source")?
                .entry(line)
                .or_default() |= hit;
        } else if row == "end_of_record" {
            current = None;
        }
    }
    let mut global = Score::default();
    let mut failures = Vec::new();
    for (path, domain) in domains {
        let lines = files
            .get(path)
            .with_context(|| format!("no coverage for {}", path.display()))?;
        let mut local = Score::default();
        for &hit in lines.values() {
            local.add(hit);
            global.add(hit);
        }
        if let Err(error) = local.require(&path.to_string_lossy(), domain.minimum()) {
            let missing = lines
                .iter()
                .filter(|(_, hit)| !**hit)
                .map(|(line, _)| line.to_string())
                .collect::<Vec<_>>();
            failures.push(format!("{error}, uncovered lines {}", missing.join(", ")));
        }
    }
    if let Err(error) = global.require("global coverage", 95) {
        failures.push(error.to_string());
    }
    let mut changed = None;
    for row in diff.lines() {
        if row.starts_with("diff --git ") {
            changed = None;
        } else if let Some(path) = row.strip_prefix("+++ b/") {
            changed = Some(Path::new(path.trim_end_matches('\t')));
        } else if let Some(hunk) = row.strip_prefix("@@ ") {
            let path = changed.context("unrecognized diff source")?;
            if !domains.contains_key(path) {
                continue;
            }
            let range = hunk
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.strip_prefix('+'))
                .context("invalid diff hunk")?;
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            let first = start.parse::<u64>()?;
            let end = first.checked_add(count.parse()?).context("diff overflow")?;
            for (line, hit) in files[path].range(first..end) {
                if !hit {
                    failures.push(format!("new lines below 100% in {}:{line}", path.display()));
                }
            }
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn mutations(domains: &Domains, data: &str, full: bool) -> Result<()> {
    let report: serde_json::Value = serde_json::from_str(data)?;
    let mut global = Score::default();
    let mut critical = Score::default();
    for row in report["outcomes"].as_array().context("missing outcomes")? {
        if row["scenario"] == "Baseline" {
            ensure!(row["summary"] == "Success", "baseline failed");
            continue;
        }
        let file = row["scenario"]["Mutant"]["file"]
            .as_str()
            .context("invalid mutant")?;
        let domain = domains
            .get(Path::new(file))
            .context("unregistered mutant")?;
        let killed = match row["summary"].as_str() {
            Some("Unviable") => {
                eprintln!("uncompilable {file}");
                continue;
            }
            Some("CaughtMutant") => true,
            Some("MissedMutant") => false,
            other => bail!("rerun required: {other:?}"),
        };
        global.add(killed);
        if domain.minimum() == 100 {
            ensure!(full || killed, "critical survivor in {file}");
            critical.add(killed);
        }
    }
    global.require("mutation score", 90)?;
    if critical.total > 0 {
        critical.require("critical score", 95)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let root = env::current_dir()?.canonicalize()?;
    let args: Vec<_> = env::args().skip(1).collect();
    let task = args
        .first()
        .context("expected registry, coverage or mutants")?
        .as_str();
    let full = args.get(1).is_some_and(|s| s == "--full");
    ensure!(
        matches!(task, "registry" | "coverage" | "mutants") && args.len() == 1 + usize::from(full),
        "invalid metrics arguments"
    );
    let domains = registry(&root)?;
    if domains.is_empty() {
        println!("Product metrics N/A: only reviewed empty entry points");
        return Ok(());
    }
    if task == "registry" {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let patch = tmp.path().join("changes.diff");
    let mut diff = String::new();
    if !full {
        let mut cmd = Command::new("git");
        cmd.args([
            "--no-replace-objects",
            "diff",
            "--no-color",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
        ]);
        if task == "coverage" {
            cmd.arg("-U0");
        }
        let out = cmd
            .args([env::var("BASE_SHA")?, env::var("HEAD_SHA")?])
            .args(["--", "crates"])
            .output()?;
        ensure!(out.status.success(), "git diff failed");
        diff = String::from_utf8(out.stdout)?;
        if task == "mutants" && diff.is_empty() {
            println!("No changes under crates/ to mutate");
            return Ok(());
        }
        fs::write(&patch, &diff)?;
    }
    if task == "coverage" {
        let report = tmp.path().join("lines.info");
        let status = Command::new("scripts/coverage").arg(&report).status()?;
        ensure!(status.success(), "cargo llvm-cov failed");
        coverage(&root, &domains, &fs::read_to_string(report)?, &diff)
    } else {
        let mut cmd = Command::new("cargo");
        cmd.args(["mutants", "--workspace", "--cargo-arg=--locked", "--output"])
            .arg(tmp.path());
        if !full {
            cmd.arg("--in-diff").arg(patch);
        }
        // Server mutation runs must exercise the same database cases as e2e.
        let needs_database = full
            || diff
                .lines()
                .any(|line| line.starts_with("+++ b/crates/maana-server/src/"));
        if needs_database {
            ensure!(
                env::var("MAANA_TEST_DATABASE_URL").is_ok_and(|s| !s.is_empty()),
                "server mutation tests require a disposable MAANA_TEST_DATABASE_URL with CREATEDB"
            );
            cmd.args(["--", "--", "--include-ignored"]);
        }
        let status = cmd.status()?;
        ensure!(
            matches!(status.code(), Some(0 | 2)),
            "cargo mutants failed: {status}"
        );
        mutations(
            &domains,
            &fs::read_to_string(tmp.path().join("mutants.out/outcomes.json"))?,
            full,
        )
    }
}
