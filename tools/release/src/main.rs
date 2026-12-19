//! Rehearse a native release in a disposable prefix without publication.

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

const BINARIES: [&str; 2] = ["maana", "maana-server"];
const PAYLOAD: [&str; 4] = ["LICENSE", BINARIES[0], BINARIES[1], "sbom.spdx.json"];
const NAMESPACE: &str = "maana-release";

fn run(command: &mut Command) -> Result<Vec<u8>> {
    let output = command
        .output()
        .with_context(|| format!("cannot run {command:?}"))?;
    ensure!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn manifest(bundle: &Path) -> Result<String> {
    let mut entries = String::new();
    for item in PAYLOAD {
        let digest = Sha256::digest(fs::read(bundle.join(item))?);
        writeln!(entries, "{digest:x}  {item}")?;
    }
    Ok(entries)
}

fn sign(bundle: &Path, private: &Path) -> Result<PathBuf> {
    let key = private.join("ephemeral");
    let allowed = private.join("allowed_signers");
    let sums = bundle.join("SHA256SUMS");
    fs::write(&sums, manifest(bundle)?)?;
    run(Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-C", NAMESPACE, "-N", "", "-f"])
        .arg(&key))?;
    let public = fs::read_to_string(key.with_extension("pub"))?;
    fs::write(&allowed, format!("maana {public}"))?;
    run(Command::new("ssh-keygen")
        .args(["-q", "-Y", "sign", "-f"])
        .arg(&key)
        .args(["-n", NAMESPACE])
        .arg(sums))?;
    fs::remove_file(key)?;
    Ok(allowed)
}

fn verify(bundle: &Path, allowed: &Path) -> Result<()> {
    let mut expected = PAYLOAD.map(std::ffi::OsString::from).to_vec();
    expected.extend(["SHA256SUMS".into(), "SHA256SUMS.sig".into()]);
    for entry in fs::read_dir(bundle)? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "expected regular files");
        let Some(index) = expected.iter().position(|name| name == &entry.file_name()) else {
            bail!("unexpected contents");
        };
        expected.swap_remove(index);
    }
    ensure!(expected.is_empty(), "missing files: {expected:?}");
    let sums = bundle.join("SHA256SUMS");
    let signature = Command::new("ssh-keygen")
        .args(["-Y", "verify", "-f"])
        .arg(allowed)
        .args(["-I", "maana", "-n", NAMESPACE, "-s"])
        .arg(bundle.join("SHA256SUMS.sig"))
        .stdin(fs::File::open(&sums)?)
        .output()?;
    ensure!(signature.status.success(), "signature rejected");
    ensure!(
        fs::read_to_string(sums)? == manifest(bundle)?,
        "checksum mismatch"
    );
    Ok(())
}

fn check_sbom(metadata: &Value, sbom: &Value) -> Result<usize> {
    let expected = metadata["packages"]
        .as_array()
        .context("missing Cargo packages")?;
    ensure!(!expected.is_empty(), "empty Cargo workspace");
    let packages = sbom["packages"]
        .as_array()
        .context("missing SBOM inventory")?;
    for package in expected {
        let name = package["name"].as_str().context("missing crate name")?;
        let version = package["version"]
            .as_str()
            .context("missing crate version")?;
        ensure!(
            packages
                .iter()
                .any(|p| p["name"] == name && p["versionInfo"] == version),
            "missing package in SBOM: {name} {version}"
        );
    }
    Ok(expected.len())
}

fn smoke(bundle: &Path, prefix: &Path) -> Result<()> {
    fs::create_dir(prefix)?;
    let foreign = prefix.join("unmanaged");
    fs::write(&foreign, "keep")?;
    // No earlier distribution exists. Exercise replacement with the same build.
    for _ in 0..2 {
        for name in BINARIES {
            let installed = prefix.join(name);
            let staged = installed.with_extension("new");
            fs::copy(bundle.join(name), &staged)?;
            fs::rename(staged, &installed)?;
            let output = tempfile::tempfile()?;
            let mut child = Command::new(&installed)
                .arg("--version")
                .env_clear()
                .env("HOME", prefix)
                .current_dir(prefix)
                .stdin(Stdio::null())
                .stdout(output.try_clone()?)
                .stderr(output.try_clone()?)
                .spawn()?;
            let Some(status) = child.wait_timeout(Duration::from_secs(10))? else {
                child.kill()?;
                child.wait()?;
                bail!("{name} timed out");
            };
            ensure!(status.success(), "{name} exited with {status}");
            ensure!(
                output.metadata()?.len() > 0,
                "missing version output from {name}"
            );
        }
    }
    for name in BINARIES {
        fs::remove_file(prefix.join(name))?;
    }
    ensure!(
        fs::read_dir(prefix)?.count() == 1 && fs::read(foreign)? == b"keep",
        "installation prefix changed"
    );
    Ok(())
}

fn main() -> Result<()> {
    let work = tempfile::tempdir()?;
    let root = work.path().canonicalize()?;
    let target = root.join("target");
    let bundle = root.join("dist");
    fs::create_dir(&bundle)?;
    run(Command::new("cargo")
        .args([
            "build",
            "--locked",
            "--release",
            "--workspace",
            "--bins",
            "--target-dir",
        ])
        .arg(&target))?;
    for name in BINARIES {
        fs::copy(target.join("release").join(name), bundle.join(name))?;
    }
    fs::copy("LICENSE", bundle.join("LICENSE"))?;
    let metadata = run(Command::new("cargo").args([
        "metadata",
        "--locked",
        "--format-version=1",
        "--all-features",
    ]))?;
    let sbom = run(Command::new("syft")
        .env("SYFT_CHECK_FOR_APP_UPDATE", "false")
        .args(["scan", "file:Cargo.lock", "-q", "-o", "spdx-json"]))?;
    let count = check_sbom(
        &serde_json::from_slice(&metadata)?,
        &serde_json::from_slice(&sbom)?,
    )?;
    fs::write(bundle.join("sbom.spdx.json"), sbom)?;
    let allowed = sign(&bundle, &root)?;
    verify(&bundle, &allowed)?;
    smoke(&bundle, &root.join("prefix"))?;
    for _ in 0..2 {
        run(Command::new("scripts/install")
            .env("MAANA_SIGNERS", &allowed)
            .env("MAANA_BUNDLE", &bundle)
            .env("MAANA_BIN_DIR", root.join("bin"))
            .stdin(Stdio::null()))?;
    }
    fs::write(root.join("bin/maana"), "foreign")?;
    ensure!(
        !Command::new("scripts/install")
            .env("MAANA_SIGNERS", &allowed)
            .env("MAANA_BUNDLE", &bundle)
            .env("MAANA_BIN_DIR", root.join("bin"))
            .stderr(Stdio::null())
            .status()?
            .success(),
        "installer overwrote foreign binary"
    );
    ensure!(
        fs::read(root.join("bin/maana"))? == b"foreign",
        "foreign content changed"
    );
    verify(&bundle, &allowed)?;
    work.close()?;
    println!(
        "Native dry run passed on {} {}, {count} packages checked, no publication",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    Ok(())
}
