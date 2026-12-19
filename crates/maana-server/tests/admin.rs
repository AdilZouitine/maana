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

#[test]
fn healthcheck_requires_a_complete_success_status_on_loopback() -> std::io::Result<()> {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    for (bind, wildcard) in [
        ("127.0.0.1:0", "127.0.0.1"),
        ("127.0.0.1:0", "0.0.0.0"),
        ("[::1]:0", "[::]"),
    ] {
        for (status, success) in [
            ("200 OK", true),
            ("503 Unavailable", false),
            ("2000 Invalid", false),
        ] {
            let listener = TcpListener::bind(bind)?;
            let address = format!("{wildcard}:{}", listener.local_addr()?.port());
            let mut probe = Command::new(env!("CARGO_BIN_EXE_maana-server"))
                .env_remove("DATABASE_URL")
                .env("MAANA_BIND", address)
                .arg("healthcheck")
                .spawn()?;
            listener.set_nonblocking(true)?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let (mut client, peer) = loop {
                match listener.accept() {
                    Ok(pair) => break pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if probe.try_wait()?.is_some() || std::time::Instant::now() >= deadline {
                            let _ = probe.kill();
                            let _ = probe.wait();
                            return Err(std::io::Error::other("health probe did not connect"));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(e) => return Err(e),
                }
            };
            client.set_nonblocking(false)?;
            client.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
            assert!(peer.ip().is_loopback());
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                client.read_exact(&mut byte)?;
                request.push(byte[0]);
                assert!(request.len() < 4096);
            }
            assert!(request.starts_with(b"GET /v1/health HTTP/1.1\r\n"));
            let response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
            client.write_all(response.as_bytes())?;
            drop(client);
            assert_eq!(probe.wait()?.success(), success, "{status}");
        }
    }
    Ok(())
}

#[test]
fn version_does_not_require_a_database() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_maana-server"))
        .env_remove("DATABASE_URL")
        .arg("--version")
        .output()?;
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        format!("maana-server {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    Ok(())
}
