use super::*;

#[test]
fn machine_directory_is_a_stable_hex_digest() -> Result<()> {
    let identity = host()?;
    assert_eq!(identity.len(), 64);
    assert!(identity.bytes().all(|c| c.is_ascii_hexdigit()));
    assert!(identity == host()?);
    Ok(())
}

#[test]
fn interrupted_enrollment_is_distinguishable_from_a_new_device() -> Result<()> {
    for orphan in ["state.json", "config.toml"] {
        let home = tempfile::tempdir()?;
        let root = home.path().join("device");
        let _lock = lock(&root, "write.lock", true)?;
        assert!(load(&root)?.is_none());
        write(&root.join(orphan), b"partial")?;
        assert!(load(&root).is_err());
    }
    Ok(())
}

#[test]
fn system_path_aliases_do_not_authorize_nested_symbolic_links() -> Result<()> {
    #[cfg(target_os = "macos")]
    for path in ["/var", "/tmp"] {
        validate_path(Path::new(path))?;
    }
    let dir = tempfile::tempdir()?;
    let link = dir.path().join("tmp");
    std::os::unix::fs::symlink(dir.path(), &link)?;
    assert!(validate_path(&link.join("config.toml")).is_err());
    Ok(())
}
