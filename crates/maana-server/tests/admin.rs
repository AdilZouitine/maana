use std::process::Command;

#[test]
fn help_documents_invitation_and_purge() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_maana-server"))
        .arg("--help")
        .output()?;
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("user invite"));
    assert!(help.contains("user delete"));
    Ok(())
}
