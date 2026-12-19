use super::*;
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn ownership_checks_reject_a_different_effective_user() -> Result<()> {
    let current = rustix::process::geteuid().as_raw();
    owned(current)?;
    assert!(owned(current.wrapping_add(1)).is_err());
    Ok(())
}

#[test]
fn source_descriptors_and_size_limits_guard_snapshot_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let transcript = root.join("sample.jsonl");
    let file = File::create(&transcript)?;
    file.set_len(2_000_000)?;
    let parent = open_dir(&root)?;
    assert_eq!(
        snapshot(&parent, OsStr::new("sample.jsonl"))?.len(),
        2_000_000
    );
    file.set_len(134_217_729)?;
    assert!(snapshot(&parent, OsStr::new("sample.jsonl")).is_err());
    file.set_len(10)?;
    assert!(open_dir(&transcript).is_err());
    symlink(&transcript, root.join("unsafe.jsonl"))?;
    assert!(snapshot(&parent, OsStr::new("unsafe.jsonl")).is_err());
    symlink(&root, root.join("cycle"))?;
    assert!(open_dir(&root.join("cycle")).is_err());
    let inventory = scan(&BTreeMap::from([("cursor".into(), root.clone())]))?;
    for name in ["unsafe.jsonl", "cycle"] {
        assert!(
            inventory
                .unknown
                .contains(&digest(root.join(name).as_os_str().as_bytes()))
        );
    }
    assert!(inventory.sessions.is_empty());
    assert!(
        DIRECTORY_FLAGS.contains(
            OFlags::CLOEXEC
                .union(OFlags::NOFOLLOW)
                .union(OFlags::DIRECTORY)
        )
    );
    assert!(
        FILE_FLAGS.contains(
            OFlags::CLOEXEC
                .union(OFlags::NOFOLLOW)
                .union(OFlags::NONBLOCK)
        )
    );
    Ok(())
}

#[test]
fn nesting_limit_applies_to_every_descent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let roots = BTreeMap::from([("claude".into(), root.clone())]);
    let mut child = root;
    for _ in 0..16 {
        child.push("sub");
        fs::create_dir(&child)?;
    }
    fs::write(
        child.join("a.jsonl"),
        br#"{"sessionId":"abc","repo":"org/team"}"#,
    )?;
    assert!(scan(&roots)?.sessions.contains_key("claude:abc"));
    fs::create_dir(child.join("extra"))?;
    assert!(scan(&roots).is_err());
    Ok(())
}

#[test]
fn only_an_unfinished_final_record_may_be_incomplete() {
    assert!(repository("unqualified").is_none());
    assert!(repository("org/team/repo").is_some());
    let start = r#"{"sessionId":"abc","repo":"org/team"}"#;
    let pending = format!("{start}\n{{");
    assert!(parse(pending.as_bytes(), "cursor").is_some());
    assert!(parse(format!("{pending}\n").as_bytes(), "cursor").is_none());
    assert!(parse(format!("{pending}\n{start}\n").as_bytes(), "cursor").is_none());
}
