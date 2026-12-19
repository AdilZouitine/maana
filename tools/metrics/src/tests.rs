use super::*;

#[test]
fn merged_hits_preserve_stricter_limits() -> Result<()> {
    let report = format!(
        "SF:a.rs\nDA:1,0\nDA:2,1\nend_of_record\nSF:a.rs\nDA:2,0\n{}",
        (3..=50).map(|i| format!("DA:{i},1\n")).collect::<String>()
    );
    let run = |domain, diff| {
        coverage(
            Path::new("/tmp"),
            &Domains::from([("a.rs".into(), domain)]),
            &report,
            diff,
        )
    };
    run(Domain::Parser, "+++ b/a.rs\n@@ -0,0 +2 @@")?;
    for reason in [
        run(Domain::Parser, "+++ b/a.rs\n@@ -0,0 +1 @@"),
        run(Domain::Core, ""),
    ] {
        assert!(reason.unwrap_err().to_string().contains("100%"));
    }
    Ok(())
}

#[test]
fn mutation_thresholds_and_infrastructure_failures() {
    let run = |domain, summary: &str, full| {
        let row =
            |status: &str| serde_json::json!({"scenario":{"Mutant":{"file":"a"}},"summary":status});
        let mut rows = vec![row("CaughtMutant"); 9];
        rows.push(row(summary));
        mutations(
            &Domains::from([("a".into(), domain)]),
            &serde_json::json!({"outcomes":rows}).to_string(),
            full,
        )
    };
    assert!(run(Domain::Infra, "MissedMutant", false).is_ok());
    assert!(run(Domain::Core, "Unviable", false).is_ok());
    for (status, full, msg) in [
        ("MissedMutant", false, "critical survivor"),
        ("MissedMutant", true, "95%"),
        ("Timeout", false, "rerun"),
    ] {
        assert!(
            run(Domain::Core, status, full)
                .unwrap_err()
                .to_string()
                .contains(msg)
        );
    }
}

#[test]
fn new_module_requires_benchmark() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    for (path, body) in EMPTY {
        let entry = root.join(path);
        fs::create_dir_all(entry.parent().unwrap())?;
        fs::write(entry, body)?;
    }
    fs::create_dir(root.join("scripts"))?;
    let targets = root.join("scripts/targets.json");
    fs::write(&targets, "{}")?;
    assert!(registry(&root)?.is_empty());
    fs::write(
        root.join("crates/maana-core/src/new.rs"),
        "pub fn added() {}",
    )?;
    assert!(
        registry(&root)
            .err()
            .unwrap()
            .to_string()
            .contains("unregistered")
    );
    fs::write(
        &targets,
        r#"{"crates/maana-core/src/new.rs":{"domain":"core","test":"test","fixture":"fixture","contract":"contract","benchmark":"benchmark"}}"#,
    )?;
    for file in ["test", "fixture", "contract"] {
        fs::write(root.join(file), "sample")?;
    }
    assert!(
        registry(&root)
            .err()
            .unwrap()
            .to_string()
            .contains("benchmark")
    );
    fs::write(root.join("benchmark"), "sample")?;
    assert_eq!(registry(&root)?.len(), 1);
    Ok(())
}

#[test]
fn real_lint_and_failed_test_are_detected() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    fs::create_dir(tmp.path().join("src"))?;
    fs::write(
        tmp.path().join("Cargo.toml"),
        "[package]\nname='probe'\nversion='0.1.0'\nedition='2024'",
    )?;
    for (source, args, reason) in [
        (
            "pub fn bad() {let unused = 1;}",
            vec!["clippy", "--offline", "--", "-Dwarnings"],
            "unused variable",
        ),
        (
            "#[test] fn red(){panic!(\"deliberate failing test\");}",
            vec!["test", "--offline"],
            "deliberate failing test",
        ),
    ] {
        fs::write(tmp.path().join("src/lib.rs"), source)?;
        let out = Command::new("cargo")
            .current_dir(tmp.path())
            .args(args)
            .output()?;
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&[out.stderr, out.stdout].concat()).contains(reason));
    }
    Ok(())
}

#[test]
fn report_all_uncovered_modules_and_new_lines_together() {
    let domains = Domains::from([
        ("a.rs".into(), Domain::Core),
        ("b.rs".into(), Domain::Privacy),
    ]);
    let error = coverage(
        Path::new("/tmp"),
        &domains,
        "SF:a.rs\nDA:4,0\nend_of_record\nSF:b.rs\nDA:7,0\nend_of_record\n",
        "+++ b/b.rs\n@@ -0,0 +7 @@",
    )
    .unwrap_err()
    .to_string();
    for reason in ["a.rs", "b.rs", "global coverage", "new lines", "b.rs:7"] {
        assert!(error.contains(reason), "{error}");
    }
}
