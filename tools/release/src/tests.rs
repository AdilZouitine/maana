use super::*;
use std::os::unix::fs::symlink;

fn rejects(change: impl FnOnce(&Path) -> Result<()>, reason: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let bundle = root.path().join("dist");
    fs::create_dir(&bundle)?;
    for item in PAYLOAD {
        fs::write(bundle.join(item), "synthetic")?;
    }
    let allowed = sign(&bundle, root.path())?;
    verify(&bundle, &allowed)?;
    change(&bundle)?;
    assert_eq!(verify(&bundle, &allowed).unwrap_err().to_string(), reason);
    Ok(())
}

#[test]
fn rejects_stray_files() -> Result<()> {
    rejects(
        |dir| Ok(fs::write(dir.join("extra"), "unexpected")?),
        "unexpected contents",
    )
}

#[test]
fn rejects_symlink_even_with_matching_bytes() -> Result<()> {
    rejects(
        |dir| {
            let client = dir.join("maana");
            fs::remove_file(&client)?;
            symlink("maana-server", client)?;
            Ok(())
        },
        "expected regular files",
    )
}

#[test]
fn rejects_corruption() -> Result<()> {
    rejects(
        |dir| Ok(fs::write(dir.join("maana"), "bad")?),
        "checksum mismatch",
    )
}

#[test]
fn rejects_unsigned_replacement_manifest() -> Result<()> {
    rejects(
        |dir| {
            fs::write(dir.join("maana"), "bad")?;
            fs::write(dir.join("SHA256SUMS"), manifest(dir)?)?;
            Ok(())
        },
        "signature rejected",
    )
}

#[test]
fn rejects_missing_sbom_package() {
    let metadata = serde_json::json!({"packages":[{"name":"maana-core","version":"0.1.0"}]});
    let sbom = serde_json::json!({"packages":[]});
    assert_eq!(
        check_sbom(&metadata, &sbom).unwrap_err().to_string(),
        "missing package in SBOM: maana-core 0.1.0"
    );
}
